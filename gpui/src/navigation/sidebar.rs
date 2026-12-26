use super::*;
use gpui_component::tooltip::Tooltip;
use std::cell::Cell;

#[derive(Default)]
pub(crate) struct Sidebar {
    // Slots survive an SSH reconnect and do not depend on a tab's position.
    recent: Vec<u64>,
    pub(super) scroll: ScrollHandle,
    reveal: Cell<bool>,
}

impl Sidebar {
    fn visit(&mut self, slot: u64) {
        self.forget(slot);
        self.recent.push(slot);
    }

    pub(crate) fn forget(&mut self, slot: u64) {
        self.recent.retain(|&s| s != slot);
    }

    fn preferred<T>(&self, candidates: impl Iterator<Item = (u64, T)> + Clone) -> Option<T> {
        self.recent
            .iter()
            .rev()
            .find_map(|&slot| {
                candidates
                    .clone()
                    .find(|&(key, _)| key == slot)
                    .map(|(_, v)| v)
            })
            .or_else(|| candidates.into_iter().next().map(|(_, v)| v))
    }

    pub(super) fn take_reveal(&self) -> bool {
        self.reveal.replace(false)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Pick,
    Switch(SessionId),
    Connect,
    Ignore,
}

fn click_action(
    target: Option<SessionId>,
    mode: &str,
    indicator: bool,
    require_double: bool,
    double: bool,
    control: bool,
) -> Action {
    if control {
        return Action::Connect;
    }
    if let Some(id) = target {
        if double || mode == "row" || (mode == "indicator" && indicator) {
            return Action::Switch(id);
        }
        return Action::Pick;
    }
    if indicator && mode == "indicator" {
        return Action::Ignore;
    }
    if double || !require_double {
        Action::Connect
    } else {
        Action::Pick
    }
}

impl Client {
    pub(crate) fn follow_active_server(&mut self) {
        let Some(tab) = self.current() else { return };
        let Some(server) = &tab.server else { return };
        let slot = tab.slot;
        let group = self
            .servers
            .servers
            .iter()
            .find(|s| s.id == server.id)
            .unwrap_or(server)
            .group
            .clone();
        self.nav.visit(slot);
        if self.options.boolean("expandActiveGroup") {
            self.collapsed.remove(&(true, group));
        }
        self.nav
            .reveal
            .set(self.options.boolean("scrollToActiveServer"));
    }

    pub(crate) fn preferred_tab(&self, server: &str) -> Option<SessionId> {
        self.nav.preferred(
            self.tabs
                .iter()
                .filter_map(|t| (t.server.as_ref()?.id == server).then_some((t.slot, t.id))),
        )
    }

    pub(crate) fn switch_to_server_tab(
        &mut self,
        id: SessionId,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active == Some(id) {
            // Keep the terminal, pane sizes, file browser and reconnect timer intact.
            self.picked = None;
            w.focus(&self.focus);
            cx.notify();
        } else {
            self.select(Some(id), w, cx)
        }
    }

    pub(super) fn server_click(
        &mut self,
        id: &str,
        indicator: bool,
        e: &ClickEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match click_action(
            self.preferred_tab(id),
            self.options.text("openTabClick"),
            indicator,
            self.double,
            e.click_count() >= 2,
            e.modifiers().control,
        ) {
            Action::Pick => {
                self.picked = Some(id.to_owned());
                w.focus(&self.focus);
                cx.notify()
            }
            Action::Switch(tab) => self.switch_to_server_tab(tab, w, cx),
            Action::Connect => {
                if let Some(server) = self.core.store.get(id) {
                    self.connect(Some(server), None, w, cx)
                }
            }
            Action::Ignore => {}
        }
    }

    pub(super) fn tab_counter(
        &self,
        server: &str,
        n: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = server.to_owned();
        let hint = self.tr("Выбрать вкладку сервера", "Choose server tab");
        let hover = self.c("active");
        row()
            .id(SharedString::from(format!("server-tabs-{server}")))
            .h(px(28.))
            .flex_shrink_0()
            .px(px(3.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |r| r.bg(hover))
            .child(
                row()
                    .justify_center()
                    .min_w(px(20.))
                    .px(px(4.))
                    .h(px(18.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(self.c("control-border"))
                    .text_size(px(11.))
                    .child(n.to_string()),
            )
            .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
            .on_click(cx.listener(move |v, e: &ClickEvent, w, cx| {
                cx.stop_propagation();
                v.dialog(Kind::ServerTabs(key.clone()), w, cx);
                if let Some(m) = v.modal.as_mut() {
                    m.anchor = Some(e.position());
                }
            }))
    }

    pub(crate) fn navigation_settings(&self, cx: &mut Context<Self>) -> Div {
        let modes = [
            ("row", self.tr("По всей строке", "Entire row")),
            (
                "indicator",
                self.tr("По области индикатора", "Status indicator area"),
            ),
            (
                "double",
                self.tr("Только двойным нажатием", "Double-click only"),
            ),
        ]
        .into_iter()
        .map(|(key, label)| (key.to_string(), label.to_string()))
        .collect();
        let mut block = div().flex().flex_col().flex_shrink_0().w_full().mt_3()
            .child(div().py_2().font_weight(FontWeight::SEMIBOLD).child(self.tr("Навигация по серверам","Server navigation")))
            .child(self.setting(
                self.tr("Переход к открытой вкладке","Switch to an open tab"),
                self.tr("В боковой панели. Для нового подключения действует настройка открытия сервера.",
                        "Applies to the sidebar. New connections use the server opening preference."),
                self.dropdown("open-tab-click",self.options.text("openTabClick"),232.,modes,cx,
                   |v,value,_,_| v.set_navigation("openTabClick",value))
            ));
        for (key, label) in [
            (
                "showTabCount",
                self.tr(
                    "Показывать число вкладок, если их несколько",
                    "Show tab count for servers with multiple tabs",
                ),
            ),
            (
                "scrollToActiveServer",
                self.tr(
                    "Прокручивать список до активного сервера",
                    "Scroll to the active server",
                ),
            ),
            (
                "expandActiveGroup",
                self.tr(
                    "Раскрывать группу активного сервера",
                    "Expand the active server’s group",
                ),
            ),
            (
                "groupActivity",
                self.tr(
                    "Подключения и активность ИИ в свёрнутых группах",
                    "Connections and AI activity in collapsed groups",
                ),
            ),
        ] {
            let on = self.options.boolean(key);
            block = block.child(self.setting(
                label,
                "",
                self.switch(key, on, cx, move |v| {
                    v.set_navigation(key, if on { "false" } else { "true" })
                }),
            ));
        }
        block
    }

    fn set_navigation(&mut self, key: &str, value: &str) {
        if self.options.set(key, value).is_ok() {
            if matches!(key, "scrollToActiveServer" | "expandActiveGroup") {
                self.follow_active_server();
            }
            self.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Sidebar, click_action};
    #[test]
    fn open_tab_gestures_never_connect_again_without_ctrl() {
        for (mode, dot, body) in [
            ("row", Action::Switch(5), Action::Switch(5)),
            ("indicator", Action::Switch(5), Action::Pick),
            ("double", Action::Pick, Action::Pick),
        ] {
            for single in [true, false] {
                assert_eq!(
                    click_action(Some(5), mode, true, !single, false, false),
                    dot
                );
                assert_eq!(
                    click_action(Some(5), mode, false, !single, false, false),
                    body
                );
                for area in [true, false] {
                    assert_eq!(
                        click_action(Some(5), mode, area, !single, true, false),
                        Action::Switch(5)
                    );
                    assert_eq!(
                        click_action(Some(5), mode, area, !single, false, true),
                        Action::Connect
                    );
                }
            }
        }
    }
    #[test]
    fn closed_servers_keep_connection_click_preference() {
        for mode in ["row", "indicator", "double"] {
            assert_eq!(
                click_action(None, mode, false, true, false, false),
                Action::Pick
            );
            assert_eq!(
                click_action(None, mode, false, true, true, false),
                Action::Connect
            );
            assert_eq!(
                click_action(None, mode, false, false, false, false),
                Action::Connect
            );
        }
        assert_eq!(
            click_action(None, "indicator", true, false, false, false),
            Action::Ignore
        );
    }
    #[test]
    fn recent_tab_survives_reordering_and_session_id_replacement() {
        let mut nav = Sidebar::default();
        for slot in [2, 3, 1, 3, 9] {
            nav.visit(slot);
        }
        assert_eq!(
            nav.preferred([(1, 10), (2, 20), (3, 30)].into_iter()),
            Some(30)
        );
        assert_eq!(
            nav.preferred([(2, 20), (3, 31), (1, 10)].into_iter()),
            Some(31)
        );
        nav.forget(3);
        assert_eq!(nav.preferred([(2, 20), (1, 10)].into_iter()), Some(10));
        assert_eq!(nav.preferred([(7, 70), (8, 80)].into_iter()), Some(70));
        assert_eq!(nav.preferred(std::iter::empty::<(u64, u64)>()), None);
    }
}
