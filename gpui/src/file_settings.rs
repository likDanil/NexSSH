use super::*;
use preferences::catalog;

impl Client {
    pub(super) fn file_settings(
        &self,
        m: &Modal,
        context: &catalog::Context<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let compact = self.viewport_width < 950.;
        let mut opening = self.settings_card();
        let mut listing = self.settings_card();
        for r in catalog::rows(&self.options, "files", context) {
            match r.key.as_str() {
                "editor" => {
                    let options = r.choices.into_iter().map(|c| (c.value, c.label)).collect();
                    opening = opening.child(
                        self.settings_intro(
                            "edit",
                            &r.label,
                            &r.hint,
                            self.dropdown(
                                "editor",
                                &r.value,
                                284.,
                                options,
                                cx,
                                |v, value, _, _| v.patch("editor", value),
                            )
                            .when(compact, |b| b.w_full()),
                        ),
                    );
                }
                "editorCommand" => {
                    opening = opening.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .pb(px(14.))
                            .child(
                                row()
                                    .gap(px(8.))
                                    .flex_wrap()
                                    .child(div().font_weight(FontWeight::MEDIUM).child(r.label))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(self.c("text-2"))
                                            .child(r.hint),
                                    ),
                            )
                            .child(
                                row()
                                    .gap(px(8.))
                                    .child(
                                        div().flex_1().min_w_0().child(Input::new(&m.fields[1].1)),
                                    )
                                    .child(
                                        self.btn(
                                            "browse-editor",
                                            "folder",
                                            ui("editor.browse"),
                                            cx,
                                            |v, w, cx| v.browse_field(1, w, cx),
                                        )
                                        .h(px(32.))
                                        .border_1()
                                        .border_color(self.c("control-border")),
                                    ),
                            ),
                    );
                }
                "filesDoubleClick" => {
                    opening = opening.child(
                        self.setting(&r.label, "", self.preference_choices(&r, cx))
                            .gap(px(12.))
                            .border_t_1()
                            .border_b_0()
                            .border_color(self.c("border")),
                    );
                }
                "filesSort" | "filesSortDesc" => {
                    listing = listing.child(
                        self.setting(&r.label, "", self.preference_choices(&r, cx))
                            .gap(px(12.)),
                    )
                }
                "filesShowHidden" => {
                    listing = listing.child(
                        self.setting(
                            &r.label,
                            "",
                            self.switch("filesShowHidden", r.checked, cx, move |v| {
                                v.patch("filesShowHidden", if r.checked { "false" } else { "true" })
                            }),
                        )
                        .border_b_0(),
                    );
                }
                _ => {}
            }
        }

        let rules = self.options.value["editorAssociations"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        self.settings_stack()
            .child(opening)
            .child(self.settings_group(self.tr("Список файлов", "File list"), listing))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .child(
                        self.settings_heading(ui("settings.associations")).child(
                            div()
                                .text_size(px(12.))
                                .text_color(self.c("text-2"))
                                .px(px(7.))
                                .rounded(px(6.))
                                .bg(self.c("elevated"))
                                .child(rules.len().to_string()),
                        ),
                    )
                    .child(self.file_associations(m, rules, cx)),
            )
    }

    fn file_associations(
        &self,
        m: &Modal,
        rules: &[serde_json::Value],
        cx: &mut Context<Self>,
    ) -> Div {
        let compact = self.viewport_width < 950.;
        let mut programs = vec![(
            "system".to_string(),
            ui("settings.editorSystem").to_string(),
        )];
        programs.extend(self.editors.iter().cloned());
        programs.push((
            "custom".to_string(),
            ui("settings.editorCustom").to_string(),
        ));
        let mut card = self.settings_card();
        let label = |text| {
            div()
                .text_size(px(12.))
                .text_color(self.c("text-2"))
                .child(text)
        };
        let command = |field: &Entity<InputState>| {
            row()
                .gap(px(10.))
                .child(label(ui("settings.editorCommand")))
                .child(div().min_w_0().flex_1().child(Input::new(field)))
        };
        for (i, rule) in rules.iter().enumerate() {
            let extensions = rule["extensions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str())
                .map(|ext| {
                    div()
                        .rounded(px(6.))
                        .px(px(8.))
                        .py(px(4.))
                        .max_w_full()
                        .truncate()
                        .text_size(px(12.))
                        .bg(self.c("hover"))
                        .child(format!(".{}", ext.trim_start_matches('.')))
                });
            let editor = rule["editor"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("system");
            let actions = row()
                .gap(px(8.))
                .child(self.dropdown(
                    &format!("rule-{i}"),
                    editor,
                    284.,
                    programs.clone(),
                    cx,
                    move |v, value, _, _| {
                        v.options.value["editorAssociations"][i]["editor"] = value.into();
                        v.save()
                    },
                ))
                .child(self.btn(
                    format!("remove-association-{i}"),
                    "trash",
                    "",
                    cx,
                    move |v, w, cx| {
                        v.options.association(Some(i), "", "", "");
                        v.refresh_associations(w, cx)
                    },
                ));
            let mut item = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .py(px(12.))
                .border_b_1()
                .border_color(self.c("border-soft"))
                .child(
                    row()
                        .gap(px(10.))
                        .when(compact, |r| r.flex_col().items_start())
                        .child(
                            row()
                                .flex_wrap()
                                .gap(px(6.))
                                .min_w_0()
                                .when(!compact, |r| r.flex_1())
                                .children(extensions),
                        )
                        .child(actions),
                );
            if editor == "custom"
                && let Some((_, field)) = m.fields.get(15 + i)
            {
                item = item.child(command(field));
            }
            card = card.child(item);
        }

        let empty = m.fields[11].1.read(cx).value().trim().is_empty();
        let extensions = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .min_w_0()
            .when(!compact, |d| d.flex_1())
            .when(compact, |d| d.w_full())
            .child(label(ui("settings.associationExtensions")))
            .child(Input::new(&m.fields[11].1));
        let program = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(label(self.tr("Программа", "Program")))
            .child(self.dropdown(
                "association",
                &m.association,
                284.,
                programs,
                cx,
                |v, value, _, _| v.modal.as_mut().unwrap().association = value.to_owned(),
            ));
        let add = self
            .btn(
                "add-association",
                "plus",
                ui("settings.associationAdd"),
                cx,
                |v, w, cx| {
                    let m = v.modal.as_mut().unwrap();
                    let extensions = m.fields[11].1.read(cx).value();
                    if extensions.trim().is_empty() {
                        return;
                    }
                    let command = m.fields[12].1.read(cx).value();
                    v.options
                        .association(None, &extensions, &m.association, &command);
                    v.refresh_associations(w, cx)
                },
            )
            .h(px(32.))
            .gap(px(6.))
            .px(px(14.))
            .justify_center()
            .bg(self.c("primary"))
            .text_color(self.c("primary-text"))
            .when(empty, |b| b.opacity(0.45).cursor_not_allowed());
        let form = div().flex().flex_col().py(px(14.)).gap(px(10.))
            .child(label(self.tr(
                "Для этих расширений выбранная программа заменит редактор по умолчанию.",
                "Files with these extensions open in the selected program instead of the default editor.")))
            .child(row().gap(px(10.)).items_end()
                .when(compact, |r| r.flex_col().items_start())
                .child(extensions)
                .child(row().items_end().gap(px(10.)).child(program).child(add)))
            .when(m.association == "custom", |d| d.child(command(&m.fields[12].1)));
        card.child(form)
    }

    fn refresh_associations(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.save();
        let scroll = self.modal.as_ref().unwrap().scroll.clone();
        let association = self.modal.as_ref().unwrap().association.clone();
        let parent = self.modal.as_mut().unwrap().return_modal.take();
        self.dialog(Kind::Settings, w, cx);
        let m = self.modal.as_mut().unwrap();
        m.page = 3;
        m.association = association;
        m.return_modal = parent;
        m.scroll = scroll;
    }
}
