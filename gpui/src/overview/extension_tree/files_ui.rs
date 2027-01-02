use super::*;

impl Client {
    pub(super) fn ui_file_items(&self) -> Vec<Value> {
        let Some(f) = &self.files else { return vec![] };
        self.file_entries(f).into_iter().map(|e|json!({
            "id":sftp::join(&f.path,&e.name),"name":e.name,"directory":files::directory(e),
            "selected":f.selected.as_ref()==Some(&e.name),"bytes":e.size,"permissions":e.permissions,
            "modified":files::timestamp(e.modified,self.english)
        })).collect()
    }
    pub(crate) fn ui_files_revision(&self) -> u64 {
        let Some(f) = &self.files else { return 0 };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            &f.path,
            f.busy,
            &f.last_error,
            &f.selected,
            self.file_sort,
            self.active,
        )
            .hash(&mut h);
        for e in &f.entries {
            (&e.name, e.size, e.modified, e.mode, files::directory(e)).hash(&mut h);
        }
        h.finish()
    }

    pub(super) fn ui_file_action(
        &mut self,
        action: &str,
        id: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action == "file_close" {
            self.files = None;
            w.focus(&self.focus);
            return;
        }
        let Some(f) = self.files.as_ref().filter(|f| !f.busy) else {
            return;
        };
        match action {
            "file_up" => self.list_files(sftp::join(&f.path, ".."), None),
            "file_refresh" => self.list_files(f.path.clone(), None),
            "file_detach" => self.detach_files(w, cx),
            "file_upload" => self.dialog(Kind::Upload, w, cx),
            "file_folder" => self.dialog(Kind::Folder, w, cx),
            "file_sort_name" | "file_sort_size" | "file_sort_date" => {
                let col = match action {
                    "file_sort_name" => 0,
                    "file_sort_size" => 1,
                    _ => 2,
                };
                self.file_sort = (col, self.file_sort.0 == col && !self.file_sort.1);
            }
            _ => {
                // Resolve against the live, visible directory. Never use an arbitrary DLL path.
                let Some(entry) = self.file_entries(f).into_iter().find(|e| {
                    if id.is_empty() {
                        Some(&e.name) == f.selected.as_ref()
                    } else {
                        sftp::join(&f.path, &e.name) == id
                    }
                }) else {
                    return;
                };
                let path = sftp::join(&f.path, &entry.name);
                let dir = files::directory(entry);
                let name = entry.name.clone();
                match action {
                    "file_open" => self.open_file(path, dir, w, cx),
                    "file_edit" if !dir => self.edit_remote(path),
                    "file_select" => {
                        if let Some(files) = &mut self.files {
                            files.selected = Some(name);
                        }
                        w.focus(&self.files_focus);
                    }
                    "file_menu" => self.dialog(Kind::FileMenu(path), w, cx),
                    "file_download" => self.dialog(Kind::Download(path), w, cx),
                    "file_rename" => self.dialog(Kind::Rename(path), w, cx),
                    "file_mode" => self.dialog(Kind::Mode(path), w, cx),
                    "file_remove" => self.dialog(Kind::Remove(path), w, cx),
                    _ => {}
                }
            }
        }
    }
}
