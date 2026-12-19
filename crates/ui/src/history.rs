use super::*;

impl Desktop {
    pub(super) fn history(&self, cx: &Context<Self>) -> Div {
        col()
            .flex_1()
            .p_5()
            .gap_3()
            .child(
                row()
                    .child("发送历史")
                    .child(div().flex_1())
                    .child(Self::button(
                        cx,
                        "clear-history",
                        "清空历史",
                        false,
                        |s, _, _| s.history.clear(),
                    )),
            )
            .child(muted(
                "仅保留本次运行最近 100 条入队数据。点击条目以 HEX 格式载入，不会自动发送。",
            ))
            .child(
                div()
                    .id("history-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .children(self.history.iter().enumerate().map(|(i, data)| {
                        let value = hex(data);
                        Self::button(cx, ("history", i), value.clone(), false, move |s, w, cx| {
                            s.input
                                .update(cx, |input, cx| input.set_value(value.clone(), w, cx));
                            s.tx_hex = true;
                            s.ending = 0;
                            s.page = Page::Terminal;
                        })
                        .justify_start()
                        .truncate()
                        .mb_1()
                        .font_family("Consolas")
                    })),
            )
    }
}
