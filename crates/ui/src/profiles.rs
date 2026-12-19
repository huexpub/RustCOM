use super::*;
use rustcom_analysis::highlight::{MAX_PATTERN_BYTES, MAX_RULES, Settings};
use std::{fs::File, io::Read, path::Path};

const MAX_PROFILES: usize = 16;
const LIMIT: usize = 1024 * 1024;
type Snapshots = Vec<(String, Settings)>;

fn validate(items: &Snapshots) -> Result<(), String> {
    if items.len() > MAX_PROFILES {
        return Err(format!("最多保存 {MAX_PROFILES} 个高亮方案"));
    }
    let mut names = BTreeSet::new();
    for (name, settings) in items {
        if name.is_empty()
            || name.trim() != name
            || name.chars().count() > 32
            || name.chars().any(char::is_control)
        {
            return Err("请输入 1–32 字的单行方案名称".into());
        }
        if !names.insert(name) {
            return Err("方案名称已存在，可使用「更新」覆盖".into());
        }
        // Regex compilation is deferred to apply_colors when switching snapshots.
        if settings.rules.len() > MAX_RULES
            || settings
                .rules
                .iter()
                .any(|r| r.pattern.len() > MAX_PATTERN_BYTES)
        {
            return Err(format!("方案「{name}」规则超限"));
        }
    }
    Ok(())
}

fn load(path: &Path) -> Result<Snapshots, String> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut data = Vec::new();
    file.take((LIMIT + 1) as u64)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() > LIMIT {
        return Err("方案文件超过 1 MiB".into());
    }
    let items = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    validate(&items)?;
    Ok(items)
}

fn commit(items: &mut Snapshots, next: Snapshots, path: Option<&Path>) -> Result<(), String> {
    validate(&next)?;
    let data = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
    if data.len() > LIMIT {
        return Err("方案文件超过 1 MiB".into());
    }
    if let Some(path) = path {
        colors::write_atomic(path, &data).map_err(|e| format!("保存方案失败：{e}"))?;
    }
    *items = next;
    Ok(())
}

#[derive(Clone, Copy)]
enum Action {
    Switch(usize),
    Update(usize),
    Delete(usize),
    Reset,
}

pub(super) struct Profiles {
    name: Entity<InputState>,
    path: Option<PathBuf>,
    items: Snapshots,
    load_error: Option<String>,
    error: Option<String>,
    pending: Option<Action>,
    expanded: bool,
}

impl Profiles {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Desktop>) -> Self {
        let path = if cfg!(test) {
            None
        } else {
            std::env::var_os("LOCALAPPDATA")
                .filter(|p| !p.is_empty())
                .map(|p| {
                    PathBuf::from(p)
                        .join("RustCOM")
                        .join("highlight-profiles.json")
                })
        };
        let loaded = match &path {
            Some(path) => load(path),
            None if cfg!(test) => Ok(Vec::new()),
            None => Err("未找到 LOCALAPPDATA".into()),
        };
        let (items, load_error) = match loaded {
            Ok(items) => (items, None),
            Err(e) => (Vec::new(), Some(format!("方案读取失败，已禁止覆盖：{e}"))),
        };
        Self {
            name: cx.new(|cx| InputState::new(window, cx).placeholder("新方案名称")),
            path,
            items,
            load_error,
            error: None,
            pending: None,
            expanded: false,
        }
    }

    pub(super) fn confirming(&self) -> bool {
        self.pending.is_some()
    }

    fn edit(&mut self, change: impl FnOnce(&mut Snapshots)) -> Result<(), String> {
        if let Some(error) = &self.load_error {
            return Err(error.clone());
        }
        let mut next = self.items.clone();
        change(&mut next);
        commit(&mut self.items, next, self.path.as_deref())
    }
}

impl Desktop {
    fn profile_result(&mut self, result: Result<(), String>, success: &str) {
        self.highlight_profiles.pending = None;
        self.highlight_profiles.error = result.err();
        self.message = self
            .highlight_profiles
            .error
            .clone()
            .unwrap_or_else(|| success.into());
    }

    fn confirm_profile(&mut self, action: Action) {
        let profiles = &mut self.highlight_profiles;
        let (result, success) = match action {
            Action::Switch(i) => {
                let settings = profiles.items[i].1.clone();
                (self.apply_colors(settings), "已应用高亮方案")
            }
            Action::Reset => (self.apply_colors(Settings::default()), "已恢复默认高亮"),
            Action::Update(i) => (
                profiles.edit(|v| v[i].1 = self.colors.settings.clone()),
                "已更新高亮方案",
            ),
            Action::Delete(i) => (
                profiles.edit(|v| {
                    v.remove(i);
                }),
                "已删除方案，当前高亮不变",
            ),
        };
        self.profile_result(result, success);
    }

    pub(super) fn profile_panel(&self, idle: bool, cx: &Context<Self>) -> Div {
        let p = &self.highlight_profiles;
        let mut panel = col().gap_2().flex_shrink_0();
        if let Some(action) = p.pending {
            let prompt = match action {
                Action::Switch(i) => format!("用「{}」替换当前高亮设置？", p.items[i].0),
                Action::Update(i) => format!("用当前设置覆盖「{}」？", p.items[i].0),
                Action::Delete(i) => format!("删除「{}」？当前设置不变。", p.items[i].0),
                Action::Reset => "恢复默认高亮并清空当前规则？已保存的方案将保留。".into(),
            };
            return panel.child(prompt).child(
                row()
                    .gap_1()
                    .child(Self::segment(
                        cx,
                        "cancel-profile",
                        "取消",
                        false,
                        true,
                        |s, _, _| s.highlight_profiles.pending = None,
                    ))
                    .child(Self::segment(
                        cx,
                        "confirm-profile",
                        "确认",
                        true,
                        idle,
                        move |s, _, _| s.confirm_profile(action),
                    )),
            );
        }
        panel = panel.child(
            row()
                .justify_between()
                .child(Self::segment(
                    cx,
                    "manage-profiles",
                    format!(
                        "{} 高亮方案 · {}/{MAX_PROFILES}",
                        if p.expanded { "▾" } else { "▸" },
                        p.items.len()
                    ),
                    p.expanded,
                    idle,
                    |s, _, _| s.highlight_profiles.expanded ^= true,
                ))
                .child(Self::segment(
                    cx,
                    "reset-profile",
                    "恢复默认",
                    false,
                    idle,
                    |s, _, _| s.highlight_profiles.pending = Some(Action::Reset),
                )),
        );
        if let Some(error) = p.load_error.as_ref().or(p.error.as_ref()) {
            panel = panel.child(div().text_color(rgb(0xff8989)).child(error.clone()));
        }
        if !p.expanded || p.load_error.is_some() {
            return panel;
        }
        panel = panel
            .child(muted("编辑当前设置不会改动已保存的方案"))
            .child(
                row()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(Input::new(&p.name)))
                    .child(Self::segment(
                        cx,
                        "save-profile",
                        "另存为",
                        false,
                        idle && p.items.len() < MAX_PROFILES,
                        |s, w, cx| {
                            let p = &mut s.highlight_profiles;
                            let name = p.name.read(cx).value().trim().to_owned();
                            let result =
                                p.edit(|items| items.push((name, s.colors.settings.clone())));
                            if result.is_ok() {
                                p.name.update(cx, |input, cx| input.set_value("", w, cx));
                            }
                            s.profile_result(result, "已保存高亮方案");
                        },
                    )),
            );
        for (i, (name, settings)) in p.items.iter().enumerate() {
            let same = settings == &self.colors.settings;
            let mut line = row()
                .id(("profile", i))
                .gap_1()
                .child(div().min_w_0().flex_1().truncate().child(name.clone()));
            for (label, action, enabled) in [
                (if same { "一致" } else { "应用" }, Action::Switch(i), !same),
                ("更新", Action::Update(i), !same),
                ("删除", Action::Delete(i), true),
            ] {
                line = line.child(Self::segment(
                    cx,
                    label,
                    label,
                    false,
                    idle && enabled,
                    move |s, _, _| s.highlight_profiles.pending = Some(action),
                ));
            }
            panel = panel.child(line);
        }
        panel
    }
}

#[cfg(test)]
impl Desktop {
    pub(super) fn smoke_profiles(&mut self) {
        let saved = self.colors.settings.clone();
        assert!(self.highlight_profiles.path.is_none());
        self.highlight_profiles
            .edit(|v| v.push(("测试".into(), saved.clone())))
            .unwrap();
        self.confirm_profile(Action::Reset);
        assert_eq!(self.colors.settings, Settings::default());
        self.confirm_profile(Action::Switch(0));
        assert_eq!(self.colors.settings, saved);
        self.highlight_profiles.items[0].1.rules[0].pattern = "(".into();
        self.confirm_profile(Action::Switch(0));
        assert!(self.highlight_profiles.error.is_some());
        assert_eq!(self.colors.settings, saved);
        self.confirm_profile(Action::Update(0));
        assert_eq!(self.highlight_profiles.items[0].1, saved);
        self.confirm_profile(Action::Delete(0));
        assert!(self.highlight_profiles.items.is_empty());
        assert_eq!(self.colors.settings, saved);
    }
}

#[cfg(test)]
mod tests {
    use super::{LIMIT, MAX_PROFILES, Settings, commit, load};
    use rustcom_analysis::highlight::Rule;

    #[test]
    fn snapshots_are_independent_and_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/profiles.json");
        let mut items = load(&path).unwrap();
        assert!(items.is_empty());
        let mut current = Settings {
            esp: false,
            rules: vec![Rule {
                pattern: "异常".into(),
                bold: true,
                ..Rule::default()
            }],
            ..Settings::default()
        };
        commit(
            &mut items,
            vec![("调试".into(), current.clone())],
            Some(&path),
        )
        .unwrap();
        current.rules.clear();
        assert_eq!(load(&path).unwrap(), items);
        assert_eq!(items[0].1.rules[0].pattern, "异常");
        commit(
            &mut items,
            vec![("调试".into(), current.clone())],
            Some(&path),
        )
        .unwrap();
        assert_eq!(load(&path).unwrap()[0].1, current);
        commit(&mut items, vec![], Some(&path)).unwrap();
        assert!(load(&path).unwrap().is_empty());
        assert!(!current.esp);
    }

    #[test]
    fn invalid_edits_and_failed_writes_keep_old_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profiles.json");
        let old = vec![("A".to_string(), Settings::default())];
        let mut items = vec![];
        commit(&mut items, old.clone(), Some(&path)).unwrap();
        for name in ["", " ", "A", "a\nb", &"中".repeat(33)] {
            let mut next = old.clone();
            next.push((name.into(), Settings::default()));
            assert!(commit(&mut items, next, Some(&path)).is_err());
        }
        let too_many = (0..=MAX_PROFILES)
            .map(|i| (i.to_string(), Settings::default()))
            .collect();
        assert!(commit(&mut items, too_many, Some(&path)).is_err());
        let mut oversized = old.clone();
        oversized[0].1.rules.push(Rule {
            name: "a".repeat(LIMIT),
            pattern: "x".into(),
            ..Rule::default()
        });
        assert!(commit(&mut items, oversized, Some(&path)).is_err());
        assert!(commit(&mut items, vec![], Some(&path.join("blocked"))).is_err());
        assert_eq!(items, old);
        assert_eq!(load(&path).unwrap(), old);
    }

    #[test]
    fn reject_corrupt_duplicate_and_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profiles.json");
        for data in [
            "[",
            r#"[["A",{}],["A",{}]]"#,
            &format!("[]{}", " ".repeat(LIMIT)),
        ] {
            std::fs::write(&path, data).unwrap();
            assert!(load(&path).is_err());
        }
    }
}
