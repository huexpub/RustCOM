use super::*;
use reqwest::blocking::Client;
use rustcom_plugin_host::updates::{
    self as feed, MAX_FEED, MAX_RELEASE_JSON, MainRelease, Release,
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

type Sources = Vec<(String, String, String)>;
#[derive(Default)]
pub(super) struct Center {
    pub automatic: bool,
    pub started: bool,
    pub(super) busy: bool,
    message: String,
    available: Option<MainRelease>,
    staged: Option<Staged>,
    plugins: Vec<String>,
    epoch: u64,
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
    let url = feed::https(url)?;
    let api = url.host_str() == Some("api.github.com");
    let client = Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(timeout))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(err)?;
    let mut request = client
        .get(url)
        .header(reqwest::header::USER_AGENT, "RustCOM");
    if api {
        request = request.header(reqwest::header::ACCEPT, "application/vnd.github+json");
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
    let (_, current, _) = sources
        .iter()
        .find(|(name, _, _)| name == id)
        .ok_or("请先安装并启用声明更新地址的对应插件")?;
    let result = Release::check(&data, &release.target, current)?;
    Ok(Report::Plugin(plugin_result(id, current, Ok(result))))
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

fn plugin_result(id: &str, current: &str, result: Result<Option<Release>, String>) -> String {
    match result {
        Ok(Some(new)) => format!(
            "{id}   {current} → {}   有新版，请在插件页安装签名包",
            new.version
        ),
        Ok(None) => format!("{id}   {current}   已是最新"),
        Err(e) => format!("{id}   检查失败 · {e}"),
    }
}

impl Desktop {
    pub(super) fn invalidate_plugin_updates(&mut self) {
        self.updates.epoch = self.updates.epoch.wrapping_add(1);
        self.updates.plugins.clear();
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
        if sources.is_empty() {
            return;
        }
        self.updates
            .plugins
            .push(format!("正在检查 {} 个插件…", sources.len()));
        cx.spawn(async move |weak, cx| {
            let mut count = 0;
            for (id, version, url) in sources {
                let source = (id.clone(), version.clone(), url.clone());
                if !weak
                    .update(cx, |s, _| {
                        s.updates.epoch == epoch && s.plugins.update_sources().contains(&source)
                    })
                    .unwrap_or(false)
                {
                    break;
                }
                let task = cx.background_spawn(async move {
                    let result = get(&url, 8)
                        .and_then(|input| signed_feed(input, &format!("plugin:{id}"), &version));
                    let found = matches!(result, Ok(Some(_)));
                    (plugin_result(&id, &version, result), found)
                });
                let (line, found) = task.await;
                let _ = weak.update(cx, |s, cx| {
                    if s.updates.epoch != epoch || !s.plugins.update_sources().contains(&source) {
                        return;
                    }
                    if count == 0 {
                        s.updates.plugins.clear();
                    }
                    count += 1;
                    if found {
                        s.notify_event("更新中心", line.clone(), None);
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
            .child(muted("仅检查已启用且声明更新地址的插件，不自动安装。"))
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
