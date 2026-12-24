use super::*;
use dialogs::Kind;
use gpui::prelude::*;
use gpui_component::Sizable;
use layout::{icon, row};
pub(super) fn directory(e: &sftp::Entry) -> bool {
    e.link_to_dir || e.kind == sftp::EntryKind::Dir
}
fn timestamp(t: Option<u64>, english: bool) -> String {
    use chrono::{DateTime, Datelike, Local};
    let Some(dt) = t.and_then(|ts| DateTime::from_timestamp(ts as i64, 0)) else {
        return String::new();
    };
    let d = dt.with_timezone(&Local);
    if english {
        return d.format("%b %d, %H:%M").to_string();
    }
    let months = [
        "янв.",
        "февр.",
        "мар.",
        "апр.",
        "мая",
        "июн.",
        "июл.",
        "авг.",
        "сент.",
        "окт.",
        "нояб.",
        "дек.",
    ];
    format!(
        "{} {}, {}",
        d.day(),
        months[d.month0() as usize],
        d.format("%H:%M")
    )
}
impl Client {
    pub(super) fn edit_remote(&mut self, path: String) {
        let Some(id) = self.active else { return };
        let edits = self.edits.clone();
        let tx = self.tx.clone();
        let options = self.options.value.clone();
        self.runtime.spawn(async move {
            let result = async {
                let info = edits.open(id, &path).await.map_err(|e| format!("{e:?}"))?;
                tokio::task::spawn_blocking(move || {
                    editor::launch(&options, std::path::Path::new(&info.local_path))
                })
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())
            }
            .await;
            if let Err(e) = result {
                let _ = tx.try_send(Message::Notice(e));
            }
        });
    }
    fn file_entries<'a>(&self, files: &'a Files) -> Vec<&'a sftp::Entry> {
        let mut entries: Vec<_> = files
            .entries
            .iter()
            .filter(|e| self.options.boolean("filesShowHidden") || !e.name.starts_with('.'))
            .collect();
        let (column, desc) = self.file_sort;
        entries.sort_by(|a, b| {
            directory(b).cmp(&directory(a)).then_with(|| {
                let order = match column {
                    1 => a.size.cmp(&b.size),
                    2 => a.modified.cmp(&b.modified),
                    _ => a.name.cmp(&b.name),
                };
                if desc { order.reverse() } else { order }
            })
        });
        entries
    }
    fn open_file(&mut self, path: String, dir: bool, w: &mut Window, cx: &mut Context<Self>) {
        if dir {
            self.list_files(path, None);
        } else if self.options.text("filesDoubleClick") == "edit" {
            self.edit_remote(path)
        } else {
            self.dialog(Kind::Download(path), w, cx)
        }
        cx.notify()
    }
    pub(super) fn file_key(&mut self, key: &Keystroke, w: &mut Window, cx: &mut Context<Self>) {
        if key.key == "escape" {
            w.focus(&self.focus);
            return;
        }
        let Some(files) = self.files.as_ref().filter(|f| !f.busy) else {
            return;
        };
        let entries = self.file_entries(files);
        let cursor = entries
            .iter()
            .position(|e| Some(&e.name) == files.selected.as_ref());
        match key.key.as_str() {
            "backspace" => self.list_files(sftp::join(&files.path, ".."), None),
            "up" | "down" if !entries.is_empty() => {
                let index = cursor.map_or(0, |i| {
                    if key.key == "up" {
                        i.saturating_sub(1)
                    } else {
                        (i + 1).min(entries.len() - 1)
                    }
                });
                files.scroll.scroll_to_item(index);
                let name = entries[index].name.clone();
                self.files.as_mut().unwrap().selected = Some(name);
            }
            k if cursor.is_some() => {
                let e = entries[cursor.unwrap()];
                let path = sftp::join(&files.path, &e.name);
                match k {
                    "enter" => self.open_file(path, directory(e), w, cx),
                    "f2" => self.dialog(Kind::Rename(path), w, cx),
                    "f4" if !directory(e) => self.edit_remote(path),
                    "delete" => self.dialog(Kind::Remove(path), w, cx),
                    _ => return,
                }
            }
            _ => return,
        }
        cx.notify()
    }
    fn drop_paths(&mut self, paths: &ExternalPaths, folder: Option<&str>, cx: &mut Context<Self>) {
        let Some(files) = self
            .files
            .as_ref()
            .filter(|f| !f.busy && self.modal.is_none())
        else {
            return;
        };
        if paths.paths().is_empty() {
            return;
        }
        let dir = folder.unwrap_or(&files.path).to_owned();
        self.request_files(
            files.path.clone(),
            None,
            Some((dir, paths.paths().to_vec())),
        );
        cx.notify();
    }
    pub fn drawer(&self, files: &Files, width: f32, cx: &mut Context<Self>) -> Div {
        let muted = self.c("text-2");
        let dim = self.c("text-3");
        let hover = self.c("hover");
        let path = files.path.clone();
        let parent = sftp::join(&path, "..");
        let title = self.current().map(|t| t.title.clone()).unwrap_or_default();
        let panel_width = self.files_width.min((width - 180.).max(260.));
        let dates = panel_width > 340.;
        let mut panel = div()
            .relative()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .h_full()
            .w(px(panel_width))
            .mr(px(6.))
            .rounded(px(10.))
            .border_1()
            .border_color(self.c("border"))
            .bg(self.c("surface"))
            .overflow_hidden()
            .child(
                row()
                    .pl(px(12.))
                    .pr(px(6.))
                    .pt(px(2.))
                    .h(px(35.))
                    .flex_shrink_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.tr("Файлы", "Files")),
                    )
                    .child(
                        div()
                            .ml(px(9.))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(muted)
                            .child(title),
                    )
                    .child(
                        self.btn("up-file", "upload", "", cx, |v, w, cx| {
                            v.dialog(Kind::Upload, w, cx)
                        })
                        .w(px(24.)),
                    )
                    .child(
                        self.btn("mkdir", "folderPlus", "", cx, |v, w, cx| {
                            v.dialog(Kind::Folder, w, cx)
                        })
                        .w(px(24.)),
                    )
                    .child(
                        self.btn("refresh-files", "refresh", "", cx, move |v, _, _| {
                            v.list_files(path.clone(), None)
                        })
                        .w(px(24.)),
                    )
                    .child(
                        self.btn("close-files", "x", "", cx, |v, w, _| {
                            v.files = None;
                            w.focus(&v.focus)
                        })
                        .w(px(24.)),
                    ),
            )
            .child(
                row()
                    .h(px(28.))
                    .flex_shrink_0()
                    .px(px(8.))
                    .gap(px(2.))
                    .child(self.btn("parent", "arrowUp", "", cx, move |v, _, _| {
                        v.list_files(parent.clone(), None)
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(28.))
                            .bg(self.c("input"))
                            .rounded(px(7.))
                            .border_1()
                            .border_color(self.c("control-border"))
                            .font_family("JetBrains Mono")
                            .child(
                                Input::new(&self.location)
                                    .small()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                    ),
            );
        let mut header = row()
            .h(px(27.))
            .mt(px(7.))
            .flex_shrink_0()
            .px(px(12.))
            .text_size(px(11.))
            .text_color(dim)
            .border_y_1()
            .border_color(self.c("border-soft"));
        for (i, label) in [
            self.tr("Имя", "Name"),
            self.tr("Размер", "Size"),
            self.tr("Изменён", "Modified"),
        ]
        .into_iter()
        .enumerate()
        {
            if i == 2 && !dates {
                break;
            }
            header = header.child(
                row()
                    .id(SharedString::from(format!("column{i}")))
                    .cursor_pointer()
                    .when(i == 0, |r| r.flex_1())
                    .when(i > 0, |r| {
                        r.justify_end().w(px(if i == 1 { 66. } else { 120. }))
                    })
                    .child(label)
                    .when(i == self.file_sort.0, |r| {
                        r.child(
                            icon(if !self.file_sort.1 {
                                "chevronDown"
                            } else {
                                "chevronUp"
                            })
                            .size(px(12.)),
                        )
                    })
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.file_sort = (
                            i,
                            if i == v.file_sort.0 {
                                !v.file_sort.1
                            } else {
                                i != 0
                            },
                        );
                        v.save();
                        cx.notify()
                    })),
            );
        }
        for edit in self
            .edits
            .list()
            .into_iter()
            .filter(|e| Some(e.session_id) == self.active)
        {
            use nexssh_core::edit::EditState;
            let name = match edit.state {
                EditState::Synced => "opened",
                EditState::Uploading => "uploading",
                EditState::Conflict => "conflict",
                EditState::Denied => "denied",
                EditState::Waiting => "waiting",
                EditState::Failed => "failed",
            };
            let state = edit.error.unwrap_or_else(|| {
                i18n::tr(
                    &format!("edit.{name}"),
                    if self.english { "en" } else { "ru" },
                )
            });
            let id = edit.id;
            let line = row().px_2().flex_shrink_0().child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{} · {state}", edit.name)),
            );
            panel = panel.child(if edit.state == EditState::Synced {
                line.child(self.btn(format!("stop-{id}"), "x", "", cx, move |v, _, _| {
                    v.edits.stop(id)
                }))
            } else {
                line
            });
        }
        panel = panel.child(header);
        let mut list = div()
            .id("files")
            .track_focus(&self.files_focus)
            .track_scroll(&files.scroll)
            .overflow_y_scroll()
            .min_h_0()
            .flex_1()
            .px(px(8.));
        if files.busy {
            list = list.child(self.tr("Загрузка…", "Loading…"))
        } else {
            let entries = self.file_entries(files);
            for (i, e) in entries.iter().enumerate() {
                let dir = directory(e);
                let size = if dir {
                    String::new()
                } else {
                    let mut number = e.size as f64;
                    let mut unit = 0;
                    while number >= 1024. && unit < 4 {
                        unit += 1;
                        number /= 1024.
                    }
                    let suffix = if self.english {
                        ["B", "KB", "MB", "GB", "TB"]
                    } else {
                        ["Б", "КБ", "МБ", "ГБ", "ТБ"]
                    };
                    format!("{number:.0} {}", suffix[unit])
                };
                let file = sftp::join(&files.path, &e.name);
                let menu = file.clone();
                let folder = file.clone();
                #[cfg(windows)]
                let drag = file.clone();
                let selected = e.name.clone();
                let name = e.name.clone();
                list = list.child(
                    row()
                        .id(SharedString::from(format!("entry{i}")))
                        .h(px(28.))
                        .rounded(px(6.))
                        .pl(px(6.))
                        .pr(px(4.))
                        .when(files.selected.as_ref() == Some(&e.name), |r| {
                            r.bg(self.c("active"))
                        })
                        .cursor_pointer()
                        .hover(move |r| r.bg(hover))
                        .child(
                            icon(if dir { "folder" } else { "file" })
                                .size(px(14.))
                                .text_color(muted),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .ml(px(10.))
                                .truncate()
                                .child(e.name.clone()),
                        )
                        .child(
                            div()
                                .w(px(66.))
                                .text_right()
                                .text_size(px(11.))
                                .text_color(muted)
                                .child(size),
                        )
                        .when(dates, |r| {
                            r.child(
                                div()
                                    .w(px(120.))
                                    .text_right()
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child(timestamp(e.modified, self.english)),
                            )
                        })
                        .relative()
                        .when(dir, |r| {
                            #[cfg(windows)]
                            let r = r.children(self.drop_area(files.busy, folder.clone(), true));
                            r.drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(hover))
                                .on_drop(cx.listener(move |v, paths: &ExternalPaths, _, cx| {
                                    cx.stop_propagation();
                                    v.drop_paths(paths, Some(&folder), cx)
                                }))
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |_v, _e: &MouseDownEvent, _, _| {
                                #[cfg(windows)]
                                if let Some(id) = _v.active {
                                    _v.drag.origin = Some((_e.position, id, drag.clone()));
                                }
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |v, event: &MouseDownEvent, w, cx| {
                                if let Some(f) = &mut v.files {
                                    f.selected = Some(selected.clone());
                                    f.menu_y = event.position.y.into();
                                }
                                v.dialog(Kind::FileMenu(menu.clone()), w, cx)
                            }),
                        )
                        .on_click(cx.listener(move |v, e: &ClickEvent, w, cx| {
                            w.focus(&v.files_focus);
                            if let Some(files) = &mut v.files {
                                files.selected = Some(name.clone());
                                cx.notify();
                            }
                            if e.click_count() < 2 {
                                return;
                            }
                            v.open_file(file.clone(), dir, w, cx);
                        })),
                )
            }
        }
        let accent = self.c("green");
        #[cfg(windows)]
        let panel = panel.children(self.drop_area(files.busy, files.path.clone(), false));
        panel
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_color(accent))
            .on_drop(cx.listener(|v, paths: &ExternalPaths, _, cx| v.drop_paths(paths, None, cx)))
            .child(list)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(5.))
                    .cursor_col_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, e: &MouseDownEvent, _, cx| {
                            if e.click_count == 2 {
                                v.files_width = 380.;
                                v.save();
                                cx.notify()
                            } else {
                                v.resize_files = Some((e.position.x.into(), v.files_width))
                            }
                        }),
                    ),
            )
    }
}

pub(super) async fn upload_dropped(
    ssh: &sftp::Sftp,
    dir: &str,
    paths: Vec<PathBuf>,
) -> anyhow::Result<usize> {
    let mut existing = Vec::new();
    let mut names = std::collections::HashSet::new();
    for path in &paths {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| anyhow::anyhow!("SFTP: {}", path.display()))?;
        let target = sftp::join(dir, name);
        if !names.insert(name) || ssh.stat(&target).await.is_ok() {
            existing.push(target);
        }
    }
    if !existing.is_empty() {
        let confirm = tokio::task::spawn_blocking(move || {
            rfd::MessageDialog::new()
                .set_title("NexSSH · SFTP")
                .set_description(format!(
                    "Заменить существующие файлы? / Replace existing files?\n{}",
                    existing.join("\n")
                ))
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()
        })
        .await?;
        if confirm != rfd::MessageDialogResult::Yes {
            return Ok(0);
        }
    }
    let cancel = std::sync::atomic::AtomicBool::new(false);
    for path in &paths {
        ssh.upload_path(path, dir, &mut |_| {}, &cancel).await?;
    }
    Ok(paths.len())
}
