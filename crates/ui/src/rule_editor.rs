use super::*;
use rustcom_analysis::highlight::{MAX_RULES, Rule, Settings};

pub(super) struct RuleEditor {
    name: Entity<InputState>,
    pattern: Entity<InputState>,
    // An index equal to the rule count means append. List actions are locked while editing.
    editing: Option<usize>,
    draft: Rule,
    error: Option<String>,
}

impl RuleEditor {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Desktop>) -> Self {
        Self {
            name: cx.new(|cx| InputState::new(window, cx).placeholder("规则名称")),
            pattern: cx.new(|cx| InputState::new(window, cx).placeholder("匹配内容")),
            editing: None,
            draft: Rule::default(),
            error: None,
        }
    }
}

fn preview(rule: &Rule, text: String) -> Div {
    div()
        .min_w_0()
        .truncate()
        .px_1()
        .rounded_sm()
        .bg(rule.bg.map(gpui::rgb).unwrap_or_else(|| rgb(BG)))
        .text_color(appearance::foreground(rule.fg, rule.bg))
        .when(rule.bold, |d| d.font_weight(FontWeight::BOLD))
        .child(text)
}

impl Desktop {
    fn start_rule(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let editor = &mut self.editor;
        editor.editing = Some(index);
        editor.error = None;
        editor.draft = self
            .colors
            .settings
            .rules
            .get(index)
            .cloned()
            .unwrap_or(Rule {
                enabled: true,
                fg: Some(BLUE),
                ..Rule::default()
            });
        editor.name.update(cx, |input, cx| {
            input.set_value(editor.draft.name.clone(), window, cx)
        });
        editor.pattern.update(cx, |input, cx| {
            input.set_value(editor.draft.pattern.clone(), window, cx)
        });
    }

    fn change_rules(&mut self, change: impl FnOnce(&mut Settings)) -> bool {
        let mut settings = self.colors.settings.clone();
        change(&mut settings);
        match self.apply_colors(settings) {
            Ok(()) => {
                self.editor.error = None;
                self.message = "已保存高亮设置".into();
                true
            }
            Err(error) => {
                self.message = error.clone();
                self.editor.error = Some(error);
                false
            }
        }
    }

    fn save_rule(&mut self, cx: &Context<Self>) {
        let Some(index) = self.editor.editing else {
            return;
        };
        let mut rule = self.editor.draft.clone();
        rule.name = self.editor.name.read(cx).value().trim().to_owned();
        rule.pattern = self.editor.pattern.read(cx).value().to_string();
        if self.change_rules(|settings| {
            if let Some(old) = settings.rules.get_mut(index) {
                *old = rule;
            } else {
                settings.rules.push(rule);
            }
        }) {
            self.editor.editing = None;
        }
    }

    fn rule_palette(&self, background: bool, cx: &Context<Self>) -> Div {
        let rule = &self.editor.draft;
        let (label, selected, colors) = if background {
            (
                "背景",
                rule.bg,
                [0x632832, 0x69491d, 0x225039, 0x1b4568, 0x483267, 0x000000],
            )
        } else {
            (
                "文字",
                rule.fg,
                [0xff8989, 0xffcc66, GREEN, BLUE, 0xd3a2ff, 0xffffff],
            )
        };
        let mut palette = row().gap_1().flex_wrap().child(muted(label));
        for (i, color) in std::iter::once(None)
            .chain(colors.into_iter().map(Some))
            .enumerate()
        {
            let active = selected == color;
            palette = palette.child(
                row()
                    .id((label, i))
                    .size(px(22.))
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .border_2()
                    .border_color(rgb(if active { GREEN } else { LINE }))
                    .hover(|d| d.border_color(rgb(TEXT)))
                    .when_some(color, |d, c| {
                        d.child(div().size(px(12.)).rounded_sm().bg(if background {
                            gpui::rgb(c)
                        } else {
                            appearance::foreground(Some(c), rule.bg)
                        }))
                    })
                    .when(color.is_none(), |d| d.child(muted("无")))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if background {
                            s.editor.draft.bg = color
                        } else {
                            s.editor.draft.fg = color
                        }
                        cx.notify();
                    })),
            );
        }
        palette
    }

    fn rule_form(&self, cx: &Context<Self>) -> Div {
        let editor = &self.editor;
        let r = &editor.draft;
        let mut direction = row().gap_1().child(muted("方向"));
        for (label, value) in [("全部", None), ("RX", Some(true)), ("TX", Some(false))] {
            direction = direction.child(Self::segment(
                cx,
                label,
                label,
                r.direction == value,
                true,
                move |s, _, _| s.editor.draft.direction = value,
            ));
        }
        col()
            .gap_2()
            .flex_shrink_0()
            .child(Input::new(&editor.name))
            .child(Input::new(&editor.pattern))
            .child(
                row()
                    .gap_1()
                    .flex_wrap()
                    .child(Self::segment(
                        cx,
                        "literal",
                        "文本",
                        !r.regex,
                        true,
                        |s, _, _| s.editor.draft.regex = false,
                    ))
                    .child(Self::segment(
                        cx,
                        "regex",
                        "正则",
                        r.regex,
                        true,
                        |s, _, _| s.editor.draft.regex = true,
                    ))
                    .child(Self::segment(
                        cx,
                        "case",
                        "忽略大小写",
                        r.ignore_case,
                        true,
                        |s, _, _| s.editor.draft.ignore_case ^= true,
                    )),
            )
            .child(direction)
            .child(
                row()
                    .gap_1()
                    .flex_wrap()
                    .child(Self::segment(
                        cx,
                        "match",
                        "匹配部分",
                        !r.whole_line,
                        true,
                        |s, _, _| s.editor.draft.whole_line = false,
                    ))
                    .child(Self::segment(
                        cx,
                        "line",
                        "整行",
                        r.whole_line,
                        true,
                        |s, _, _| s.editor.draft.whole_line = true,
                    ))
                    .child(Self::segment(
                        cx,
                        "bold",
                        "粗体",
                        r.bold,
                        true,
                        |s, _, _| s.editor.draft.bold ^= true,
                    )),
            )
            .child(self.rule_palette(false, cx))
            .child(self.rule_palette(true, cx))
            .child(
                row()
                    .child(muted("预览"))
                    .child(preview(r, "Serial 123 串口".into())),
            )
            .when_some(editor.error.clone(), |d, error| {
                d.child(muted(error).text_color(rgb(0xff8989)))
            })
            .child(
                row()
                    .gap_1()
                    .flex_wrap()
                    .child(Self::segment(
                        cx,
                        "rule-enabled",
                        "启用",
                        r.enabled,
                        true,
                        |s, _, _| s.editor.draft.enabled ^= true,
                    ))
                    .child(div().flex_1())
                    .child(Self::segment(
                        cx,
                        "cancel-rule",
                        "取消",
                        false,
                        true,
                        |s, _, _| {
                            s.editor.editing = None;
                            s.editor.error = None;
                        },
                    ))
                    .child(Self::segment(
                        cx,
                        "save-rule",
                        "保存",
                        true,
                        true,
                        |s, _, cx| s.save_rule(cx),
                    )),
            )
    }

    pub(super) fn rule_panel(&self, cx: &Context<Self>) -> Div {
        let settings = &self.colors.settings;
        let count = settings.rules.len();
        let editing = self.editor.editing;
        let idle = editing.is_none() && !self.highlight_profiles.confirming();
        let mut panel = col()
            .gap_2()
            .text_size(px(13.))
            .flex_shrink_0()
            .child(self.profile_panel(editing.is_none(), cx))
            .child(muted("内置高亮"))
            .child(
                row()
                    .gap_1()
                    .flex_wrap()
                    .child(Self::segment(
                        cx,
                        "ansi",
                        "ANSI",
                        settings.ansi,
                        idle,
                        |s, _, _| {
                            s.change_rules(|v| v.ansi ^= true);
                        },
                    ))
                    .child(Self::segment(
                        cx,
                        "levels",
                        "日志级别",
                        settings.levels,
                        idle,
                        |s, _, _| {
                            s.change_rules(|v| v.levels ^= true);
                        },
                    ))
                    .child(Self::segment(
                        cx,
                        "esp",
                        "ESP",
                        settings.esp,
                        idle,
                        |s, _, _| {
                            s.change_rules(|v| v.esp ^= true);
                        },
                    )),
            )
            .child(
                row()
                    .justify_between()
                    .child(muted(format!("自定义规则 · {count}/{MAX_RULES}")))
                    .child(Self::segment(
                        cx,
                        "add-rule",
                        "+ 新增",
                        false,
                        idle && count < MAX_RULES,
                        move |s, w, cx| s.start_rule(count, w, cx),
                    )),
            );
        if editing == Some(count) {
            panel = panel.child(
                col()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(BG))
                    .child(self.rule_form(cx)),
            );
        } else if idle && let Some(error) = &self.editor.error {
            panel = panel.child(muted(error.clone()).text_color(rgb(0xff8989)));
        }
        if count > 1 {
            panel = panel.child(muted("使用 ↑ ↓ 调整优先级，后面的颜色优先"));
        }
        for (i, rule) in settings.rules.iter().enumerate() {
            let mut item =
                col()
                    .id(("highlight-rule", i))
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(BG))
                    .flex_shrink_0()
                    .child(
                        row()
                            .gap_1()
                            .child(muted(format!("{}.", i + 1)))
                            .child(div().flex_1().min_w_0().truncate().child(
                                if rule.name.is_empty() {
                                    "未命名规则".to_owned()
                                } else {
                                    rule.name.clone()
                                },
                            ))
                            .child(muted(match rule.direction {
                                Some(true) => "RX",
                                Some(false) => "TX",
                                None => "全部",
                            })),
                    );
            if editing == Some(i) {
                item = item.child(self.rule_form(cx));
            } else {
                item = item.child(preview(rule, rule.pattern.clone())).child(
                    row()
                        .gap_1()
                        .flex_wrap()
                        .child(Self::segment(
                            cx,
                            "enable",
                            if rule.enabled {
                                "已启用"
                            } else {
                                "已停用"
                            },
                            rule.enabled,
                            idle,
                            move |s, _, _| {
                                s.change_rules(|v| v.rules[i].enabled ^= true);
                            },
                        ))
                        .child(Self::segment(
                            cx,
                            "up",
                            "↑",
                            false,
                            idle && i > 0,
                            move |s, _, _| {
                                s.change_rules(|v| v.rules.swap(i, i - 1));
                            },
                        ))
                        .child(Self::segment(
                            cx,
                            "down",
                            "↓",
                            false,
                            idle && i + 1 < count,
                            move |s, _, _| {
                                s.change_rules(|v| v.rules.swap(i, i + 1));
                            },
                        ))
                        .child(Self::segment(
                            cx,
                            "edit",
                            "编辑",
                            false,
                            idle,
                            move |s, w, cx| s.start_rule(i, w, cx),
                        ))
                        .child(Self::segment(
                            cx,
                            "delete",
                            "删除",
                            false,
                            idle,
                            move |s, _, _| {
                                s.change_rules(|v| {
                                    v.rules.remove(i);
                                });
                            },
                        )),
                );
            }
            panel = panel.child(item);
        }
        panel
    }
}

#[cfg(test)]
impl Desktop {
    pub(super) fn smoke_rule_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_rule(0, window, cx);
        self.editor.draft.fg = Some(GREEN);
        self.editor.draft.bold = true;
        self.editor.draft.regex = true;
        self.editor
            .pattern
            .update(cx, |i, cx| i.set_value("(", window, cx));
        self.save_rule(cx);
        assert!(self.editor.error.is_some() && self.colors.settings.rules.is_empty());
        assert_eq!(self.editor.editing, Some(0));
        self.editor
            .pattern
            .update(cx, |i, cx| i.set_value("line1", window, cx));
    }
    pub(super) fn smoke_save_draft(&mut self, cx: &Context<Self>) -> bool {
        if self.editor.editing.is_none() {
            return false;
        }
        self.save_rule(cx);
        assert!(self.editor.error.is_none() && self.editor.editing.is_none());
        assert_eq!(self.colors.settings.rules[0].pattern, "line1");
        self.smoke_profiles();
        true
    }
}
