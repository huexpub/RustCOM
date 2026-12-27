use super::*;
use reqwest::blocking::Client;
use rustcom_plugin_host::{
    PluginUpdateSource,
    updates::{
        self as feed, MAX_FEED, MAX_RELEASE_JSON, MainRelease, PluginRelease, Release,
        ReleaseEndpoint,
    },
};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub(super) const BUILD_VERSION: &str = match option_env!("RUSTCOM_BUILD_VERSION") {
    Some(value) => value,
    None => env!("CARGO_PKG_VERSION"),
};
pub(super) const MAIN_RELEASE_API: &str = match option_env!("RUSTCOM_RELEASE_API_URL") {
    Some(value) => value,
    None => "https://api.github.com/repos/huexpub/RustCOM/releases/latest",
};

type Sources = Vec<PluginUpdateSource>;
#[derive(Default)]
pub(super) struct Center {
    pub automatic: bool,
    pub started: bool,
    pub(super) busy: bool,
    message: String,
    available: Option<MainRelease>,
    staged: Option<Staged>,
    plugins: Vec<String>,
    plugin_releases: HashMap<String, (PluginRelease, Option<String>)>,
    plugin_downloading: Option<String>,
    plugin_temp_dirs: Vec<tempfile::TempDir>,
    epoch: u64,
}
impl Center {
    pub(super) fn plugin_release(&self, id: &str) -> Option<&PluginRelease> {
        self.plugin_releases.get(id).map(|(rel, _)| rel)
    }
    pub(super) fn plugin_downloading(&self, id: &str) -> bool {
        self.plugin_downloading.as_deref() == Some(id)
    }
}
struct Staged {
    path: PathBuf,
    _lock: File,
    _dir: tempfile::TempDir,
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn get(url: &str, timeout: u64) -> Result<impl Read, String> {
    get_with_token(url, None, timeout)
}

fn get_with_token(url: &str, token: Option<&str>, timeout: u64) -> Result<impl Read, String> {
    let parsed = feed::https(url)?;
    let origin_host = parsed.host_str().map(str::to_ascii_lowercase);
    let api = origin_host.as_deref() == Some("api.github.com");
    let has_token = token.is_some_and(|t| !t.is_empty());
    let redirect_host = origin_host.clone();
    let client = Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(timeout))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 5 {
                attempt.stop()
            } else if has_token
                && attempt.url().host_str().map(str::to_ascii_lowercase) != redirect_host
            {
                // Never forward an Authorization token across cross-origin redirects.
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(err)?;
    let mut request = client
        .get(parsed)
        .header(reqwest::header::USER_AGENT, "RustCOM");
    if api {
        request = request.header(reqwest::header::ACCEPT, "application/vnd.github+json");
    }
    if let Some(tok) = token.filter(|t| !t.is_empty()) {
        request = request.header(reqwest::header::AUTHORIZATION, format!("token {tok}"));
    }
    let response = request.send().map_err(|e| err(e.without_url()))?;
    if !response.status().is_success() {
        let status = response.status();
        if api && status == reqwest::StatusCode::NOT_FOUND {
            return Err("尚无公开的 GitHub Release".into());
        }
        return Err(format!("HTTP {status}"));
    }
    Ok(response)
}

fn fetch_plugin_release(source: &PluginUpdateSource) -> Result<Option<PluginRelease>, String> {
    let token = source.token.as_deref();
    match feed::resolve_release_api(&source.url)? {
        ReleaseEndpoint::GitRelease(api_url) => {
            let mut data = Vec::new();
            get_with_token(&api_url, token, 10)?
                .take(MAX_RELEASE_JSON + 1)
                .read_to_end(&mut data)
                .map_err(err)?;
            PluginRelease::check_git_release(&data, &source.id, &source.version)
        }
        ReleaseEndpoint::SignedFeed(feed_url) => {
            let input = get_with_token(&feed_url, token, 10)?;
            signed_feed(input, &format!("plugin:{}", source.id), &source.version)
                .map(|opt| opt.map(|rel| PluginRelease::from_signed_feed(&source.id, rel)))
        }
    }
}

fn stage_plugin_release(
    release: &PluginRelease,
    token: Option<&str>,
) -> Result<(PathBuf, tempfile::TempDir), String> {
    let input = get_with_token(&release.url, token, 180)?;
    let dir = tempfile::tempdir().map_err(err)?;
    let safe_id: String = release
        .plugin_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    let path = dir.path().join(format!("{safe_id}-{}.rcom-plugin", release.version));
    let mut out = File::create_new(&path).map_err(err)?;
    io::copy(&mut input.take(release.size + 1), &mut out).map_err(err)?;
    out.sync_all().map_err(err)?;
    drop(out);
    let mut check_file = File::open(&path).map_err(err)?;
    release.verify_file(&mut check_file)?;
    Ok((path, dir))
}

fn signed_feed(input: impl Read, target: &str, current: &str) -> Result<Option<Release>, String> {
    let mut data = Vec::new();
    input
        .take(MAX_FEED + 1)
        .read_to_end(&mut data)
        .map_err(err)?;
    Release::check(&data, target, current)
}

fn write_release_json(root: &Path, data: &[u8]) -> io::Result<PathBuf> {
    fs::create_dir_all(root)?;
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    let path = root.join("update-release.json");
    temp.persist(&path).map_err(|e| e.error)?;
    Ok(path)
}

fn save_release_json(data: &[u8]) {
    if let Some(root) = preferences::root() {
        let _ = write_release_json(&root, data);
    }
}

fn fetch_main_release() -> Result<Option<MainRelease>, String> {
    let mut data = Vec::new();
    get(MAIN_RELEASE_API, 12)?
        .take(MAX_RELEASE_JSON + 1)
        .read_to_end(&mut data)
        .map_err(err)?;
    if data.len() as u64 > MAX_RELEASE_JSON {
        return Err("Release 信息超过 256 KiB".into());
    }
    let result = MainRelease::check(&data, BUILD_VERSION)?;
    save_release_json(&data);
    Ok(result)
}

enum Report {
    Main(Option<MainRelease>),
    Plugin(String),
}

fn local_report(path: &Path, sources: &Sources) -> Result<Report, String> {
    let mut data = Vec::new();
    File::open(path)
        .map_err(err)?
        .take(MAX_FEED + 1)
        .read_to_end(&mut data)
        .map_err(err)?;
    if data.len() as u64 > MAX_FEED {
        return Err("更新清单超过 64 KiB".into());
    }
    let release: Release = serde_json::from_slice(&data).map_err(err)?;
    let Some(id) = release.target.strip_prefix("plugin:") else {
        return Err("主程序更新直接检查 GitHub Release，无需本地清单".into());
    };
    let source = sources
        .iter()
        .find(|s| s.id == id)
        .ok_or("请先安装并启用声明更新地址的对应插件")?;
    let result = Release::check(&data, &release.target, &source.version)?
        .map(|rel| PluginRelease::from_signed_feed(id, rel));
    Ok(Report::Plugin(plugin_result(id, &source.version, Ok(&result))))
}

fn stage(release: &MainRelease) -> Result<Staged, String> {
    let input = get(&release.url, 180)?;
    let dir = tempfile::tempdir().map_err(err)?;
    let path = dir.path().join("rustcom.exe");
    let mut out = File::create_new(&path).map_err(err)?;
    io::copy(&mut input.take(release.size + 1), &mut out).map_err(err)?;
    out.sync_all().map_err(err)?;
    drop(out);
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    let mut lock = options.open(&path).map_err(err)?;
    release.verify_file(&mut lock)?;
    Ok(Staged {
        path,
        _lock: lock,
        _dir: dir,
    })
}

fn plugin_result(
    id: &str,
    current: &str,
    result: Result<&Option<PluginRelease>, &String>,
) -> String {
    match result {
        Ok(Some(new)) => {
            if new.notes.is_empty() {
                format!("{id}   v{current} → v{}   有新版可用", new.version)
            } else {
                format!("{id}   v{current} → v{}   {}", new.version, new.notes)
            }
        }
        Ok(None) => format!("{id}   v{current}   已是最新"),
        Err(e) => format!("{id}   检查失败 · {e}"),
    }
}

impl Desktop {
    pub(super) fn invalidate_plugin_updates(&mut self) {
        self.updates.epoch = self.updates.epoch.wrapping_add(1);
        self.updates.plugins.clear();
        self.updates.plugin_releases.clear();
    }

    pub(super) fn download_plugin_update(&mut self, plugin_id: String, cx: &mut Context<Self>) {
        if self.updates.plugin_downloading.is_some() || self.plugins.busy {
            return;
        }
        let Some((release, token)) = self.updates.plugin_releases.get(&plugin_id).cloned() else {
            return;
        };
        self.updates.plugin_downloading = Some(plugin_id.clone());
        self.updates.message = format!("正在下载插件 {plugin_id} v{}…", release.version);
        cx.notify();
        let task = cx.background_spawn(async move {
            stage_plugin_release(&release, token.as_deref())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |s, cx| {
                s.updates.plugin_downloading = None;
                match result {
                    Ok((path, dir)) => {
                        s.updates.plugin_temp_dirs.push(dir);
                        s.updates.message = format!("插件 {plugin_id} 下载校验完成，正在打开安装预览…");
                        s.navigate(Page::Plugins, cx);
                        s.inspect_package(path, cx);
                    }
                    Err(err) => {
                        s.updates.message = format!("插件 {plugin_id} 下载失败 · {err}");
                        s.notify_event("更新中心", s.updates.message.clone(), None);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn check_updates(&mut self, local: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.updates.busy {
            return;
        }
        self.updates.busy = true;
        self.updates.available = None;
        self.updates.staged = None;
        self.updates.message = "正在检查更新…".into();
        if local.is_none() {
            let epoch = self.updates.epoch.wrapping_add(1);
            self.updates.epoch = epoch;
            self.check_plugin_updates(self.plugins.update_sources(), epoch, cx);
        }
        let sources = self.plugins.update_sources();
        let task = cx.background_spawn(async move {
            let result = match &local {
                Some(path) => local_report(path, &sources),
                None => fetch_main_release().map(Report::Main),
            };
            (result, local)
        });
        cx.spawn(async move |weak, cx| {
            let (result, local) = task.await;
            let _ = weak.update(cx, |s, cx| {
                let state = &mut s.updates;
                state.busy = false;
                state.message = match result {
                    Ok(Report::Main(Some(new))) => {
                        let msg = format!(
                            "发现 RustCOM {} · {:.1} MiB",
                            new.version,
                            new.size as f64 / 1048576.
                        );
                        state.available = Some(new);
                        msg
                    }
                    Ok(Report::Main(None)) => format!("已是最新版本（当前 {BUILD_VERSION}）"),
                    Ok(Report::Plugin(line)) => {
                        state.epoch = state.epoch.wrapping_add(1);
                        state.plugins = vec![line];
                        "本地插件清单签名有效".into()
                    }
                    Err(e) => e,
                };
                if state.available.is_some() && local.is_none() {
                    let msg = state.message.clone();
                    s.notify_event("更新中心", msg, None);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn check_plugin_updates(&mut self, sources: Sources, epoch: u64, cx: &mut Context<Self>) {
        self.updates.plugins.clear();
        self.updates.plugin_releases.clear();
        if sources.is_empty() {
            return;
        }
        self.updates
            .plugins
            .push(format!("正在检查 {} 个插件…", sources.len()));
        cx.spawn(async move |weak, cx| {
            let mut count = 0;
            for source in sources {
                if !weak
                    .update(cx, |s, _| {
                        s.updates.epoch == epoch && s.plugins.update_sources().contains(&source)
                    })
                    .unwrap_or(false)
                {
                    break;
                }
                let src_clone = source.clone();
                let task = cx.background_spawn(async move {
                    let result = fetch_plugin_release(&src_clone);
                    let line = plugin_result(&src_clone.id, &src_clone.version, result.as_ref());
                    (line, result.ok().flatten())
                });
                let (line, release) = task.await;
                let _ = weak.update(cx, |s, cx| {
                    if s.updates.epoch != epoch || !s.plugins.update_sources().contains(&source) {
                        return;
                    }
                    if count == 0 {
                        s.updates.plugins.clear();
                    }
                    count += 1;
                    if let Some(rel) = release {
                        s.notify_event("更新中心", line.clone(), None);
                        s.updates
                            .plugin_releases
                            .insert(source.id.clone(), (rel, source.token.clone()));
                    }
                    s.updates.plugins.push(line);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn pick_update(&mut self, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择插件更新清单 (.json)".into()),
        });
        cx.spawn(async move |weak, cx| {
            let picked = picker.await;
            let _ = weak.update(cx, |s, cx| {
                match picked {
                    Ok(Ok(Some(mut paths))) => {
                        if let Some(path) = paths.pop() {
                            s.check_updates(Some(path), cx)
                        }
                    }
                    Ok(Ok(None)) => return,
                    _ => s.updates.message = "无法打开清单选择器".into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn download_update(&mut self, cx: &mut Context<Self>) {
        if self.updates.busy {
            return;
        }
        let Some(release) = self.updates.available.clone() else {
            return;
        };
        self.updates.busy = true;
        self.updates.message = "正在下载并校验主程序…".into();
        let task = cx.background_spawn(async move { stage(&release) });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |s, cx| {
                s.updates.busy = false;
                s.updates.message = match result {
                    Ok(staged) => {
                        s.updates.staged = Some(staged);
                        format!(
                            "{} 校验通过。安装将退出程序并重新启动。",
                            s.updates.available.as_ref().unwrap().version
                        )
                    }
                    Err(e) => format!("校验或下载失败 · {e}"),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn restart_updated(&mut self, cx: &mut Context<Self>) {
        let Some(staged) = &self.updates.staged else {
            return;
        };
        if self.plugins.busy
            || self.plugins.running().is_some()
            || !self.hub.snapshots().is_empty()
            || self.recording.running()
        {
            self.updates.message = "请先断开各页签的串口并结束插件任务，再安装更新。".into();
            return;
        }
        match replace::launch(&staged.path) {
            Ok(()) => cx.quit(),
            Err(e) => self.updates.message = e,
        }
    }

    pub(super) fn updates_view(&self, cx: &Context<Self>) -> Div {
        let state = &self.updates;
        let mut actions = row().gap_2();
        if !state.busy {
            actions = actions
                .child(Self::button(
                    cx,
                    "update-check",
                    "检查更新",
                    false,
                    |s, _, cx| s.check_updates(None, cx),
                ))
                .child(Self::button(
                    cx,
                    "update-local",
                    "导入插件清单",
                    false,
                    |s, _, cx| s.pick_update(cx),
                ));
            if state.staged.is_some() {
                actions = actions.child(Self::button(
                    cx,
                    "update-install",
                    "安装并重启",
                    true,
                    |s, _, cx| s.restart_updated(cx),
                ));
            } else if state.available.is_some() {
                actions = actions.child(Self::button(
                    cx,
                    "update-download",
                    "下载并校验",
                    true,
                    |s, _, cx| s.download_update(cx),
                ));
            }
        }
        col()
            .gap_3()
            .min_h_0()
            .flex_1()
            .child(
                row()
                    .gap_3()
                    .child(format!("RustCOM  {BUILD_VERSION}"))
                    .child(Self::button(
                        cx,
                        "update-automatic",
                        if state.automatic {
                            "启动检查已开启"
                        } else {
                            "启动检查已关闭"
                        },
                        state.automatic,
                        |s, _, _| s.updates.automatic = !s.updates.automatic,
                    )),
            )
            .child(muted(
                "主程序：启动时检查 GitHub 最新 Release，仅下载单个 rustcom.exe",
            ))
            .child(muted(format!("发布地址 · {MAIN_RELEASE_API}")))
            .child(actions)
            .child(muted(state.message.clone()))
            .child(div().h(px(1.)).bg(rgb(LINE)))
            .child("插件更新")
            .child(muted(
                "仅检查已启用且声明 GitHub / Gitea 仓库更新地址的插件，下载后仍须经签名与权限确认。",
            ))
            .when(!state.plugin_releases.is_empty(), |c| {
                let mut rows = col().gap_2();
                let mut items: Vec<&PluginRelease> =
                    state.plugin_releases.values().map(|(r, _)| r).collect();
                items.sort_by(|a, b| a.plugin_id.cmp(&b.plugin_id));
                for (idx, rel) in items.into_iter().enumerate() {
                    let pid = rel.plugin_id.clone();
                    let downloading = state.plugin_downloading(&pid);
                    rows = rows.child(
                        row()
                            .justify_between()
                            .py_1p5()
                            .px_3()
                            .rounded_md()
                            .bg(rgb(PANEL))
                            .border_1()
                            .border_color(rgb(LINE))
                            .child(
                                col()
                                    .gap_0p5()
                                    .child(format!("{}  ·  v{}", rel.plugin_id, rel.version))
                                    .when(!rel.notes.is_empty(), |d| d.child(muted(rel.notes.clone()))),
                            )
                            .child(Self::button(
                                cx,
                                ("plugin-update-dl", idx),
                                if downloading { "下载中…" } else { "下载并更新" },
                                !downloading,
                                move |s, _, cx| s.download_plugin_update(pid.clone(), cx),
                            )),
                    );
                }
                c.child(rows)
            })
            .child(
                col()
                    .id("update-results")
                    .overflow_y_scroll()
                    .min_h_0()
                    .flex_1()
                    .gap_2()
                    .children(state.plugins.iter().cloned().map(muted)),
            )
    }
}

#[cfg(test)]
#[core::prelude::v1::test]
fn latest_release_json_is_cached_in_user_folder() {
    let dir = tempfile::tempdir().unwrap();
    let data = br#"{"tag_name":"26.12.20.11","assets":[]}"#;
    let path = write_release_json(dir.path(), data).unwrap();
    assert_eq!(path.file_name().unwrap(), "update-release.json");
    assert_eq!(std::fs::read(path).unwrap(), data);
}

#[cfg(test)]
#[core::prelude::v1::test]
#[ignore = "requires a signed plugin feed and an installed-version package"]
fn offline_plugin_feed() {
    let source = PathBuf::from(std::env::var_os("RUSTCOM_TEST_PLUGIN_OLD").unwrap());
    let feed = PathBuf::from(std::env::var_os("RUSTCOM_TEST_PLUGIN_FEED").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let mut host = rustcom_plugin_host::Host::at(dir.path()).unwrap();
    let installed = host.install_package(&source, true).unwrap();
    assert!(local_report(&feed, &host.update_sources()).is_err());
    host.set_enabled(&installed.id, true).unwrap();
    let Report::Plugin(line) = local_report(&feed, &host.update_sources()).unwrap() else {
        panic!()
    };
    assert!(line.contains("有新版"));
}
