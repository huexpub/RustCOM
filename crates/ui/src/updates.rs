use super::*;
use reqwest::blocking::Client;
use rustcom_plugin_host::updates::{self as feed, APP, MAX_FEED, Release};
use std::{fs::File, io::Read, path::Path};
const VERSION: &str = env!("CARGO_PKG_VERSION");
type Sources = Vec<(String, String, String)>;
#[derive(Default)]
pub(super) struct Center {
    pub url: String,
    pub automatic: bool,
    pub started: bool,
    pub(super) busy: bool,
    message: String,
    available: Option<(Release, Option<PathBuf>)>,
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
    if url
        .host_str()
        .is_some_and(|host| host.ends_with(".invalid"))
    {
        return Err("示例地址尚未部署，请选择本地清单".into());
    }
    let client = Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(timeout))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(err)?;
    let response = client.get(url).send().map_err(|e| err(e.without_url()))?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    Ok(response)
}
fn check(input: impl Read, target: &str, current: &str) -> Result<Option<Release>, String> {
    let mut data = Vec::new();
    input
        .take(MAX_FEED + 1)
        .read_to_end(&mut data)
        .map_err(err)?;
    Release::check(&data, target, current)
}
enum Report {
    Main(Option<Release>),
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
    if let Some(id) = release.target.strip_prefix("plugin:") {
        let (_, current, _) = sources
            .iter()
            .find(|(name, _, _)| name == id)
            .ok_or("请先安装并启用声明更新地址的对应插件")?;
        let result = Release::check(&data, &release.target, current)?;
        return Ok(Report::Plugin(plugin_result(id, current, Ok(result))));
    }
    Release::check(&data, APP, VERSION).map(Report::Main)
}
fn main_feed(url: &str) -> Result<Report, String> {
    if url.is_empty() {
        return Err("未设置主程序更新地址，可选择本地清单。".into());
    }
    let release = check(get(url, 12)?, APP, VERSION)?;
    if release.as_ref().is_some_and(|r| r.url == "rustcom.exe") {
        return Err("线上清单必须提供 HTTPS 下载地址".into());
    }
    Ok(Report::Main(release))
}
fn stage(release: &Release, local: Option<&Path>) -> Result<Staged, String> {
    let input: Box<dyn Read> = if release.url == "rustcom.exe" {
        let dir = local.and_then(Path::parent).ok_or("缺少离线清单目录")?;
        Box::new(File::open(dir.join("rustcom.exe")).map_err(err)?)
    } else {
        Box::new(get(&release.url, 180)?)
    };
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
    #[cfg(test)]
    pub(super) fn update_ready(&self) -> bool {
        self.updates.staged.is_some()
    }
    pub(super) fn invalidate_plugin_updates(&mut self) {
        self.updates.epoch = self.updates.epoch.wrapping_add(1);
        self.updates.plugins.clear();
    }
    pub(super) fn check_updates(&mut self, local: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.updates.busy {
            return;
        }
        let url = self.updates.url.clone();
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
                None => main_feed(&url),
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
                            "发现 RustCOM v{} · {:.1} MiB · 清单签名有效",
                            new.version,
                            new.size as f64 / 1048576.
                        );
                        state.available = Some((new, local));
                        msg
                    }
                    Ok(Report::Main(None)) => "已是最新版本".into(),
                    Ok(Report::Plugin(line)) => {
                        state.epoch = state.epoch.wrapping_add(1);
                        state.plugins = vec![line];
                        "本地插件清单签名有效".into()
                    }
                    Err(e) => e,
                };
                if state.available.is_some() {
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
                        .and_then(|input| check(input, &format!("plugin:{id}"), &version));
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
            prompt: Some("选择签名更新清单 (.json)".into()),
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
        let Some((release, local)) = self.updates.available.clone() else {
            return;
        };
        self.updates.busy = true;
        self.updates.message = "正在读取并校验主程序…".into();
        let task = cx.background_spawn(async move { stage(&release, local.as_deref()) });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |s, cx| {
                s.updates.busy = false;
                s.updates.message = match result {
                    Ok(staged) => {
                        s.updates.staged = Some(staged);
                        format!(
                            "v{} 校验通过。安装将退出程序并重新启动。",
                            s.updates.available.as_ref().unwrap().0.version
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
                    "选择本地清单",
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
            } else if let Some((release, _)) = &state.available {
                actions = actions.child(Self::button(
                    cx,
                    "update-download",
                    if release.url == "rustcom.exe" {
                        "校验本地程序"
                    } else {
                        "下载并校验"
                    },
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
                    .child(format!("RustCOM  v{VERSION}"))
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
                "主程序更新清单 · HTTPS 地址（可留空，请勿填写访问令牌）",
            ))
            .child(Input::new(&self.update_input))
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
