use super::{button, human_date, human_size, human_time, label, media, page, Group, Row, Win};
use crate::hotkey::pretty;
use crate::trim;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4 as gtk;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

const MAX_CLIPS_SHOWN: usize = 60;

fn file_provider(path: &Path) -> gdk::ContentProvider {
    let list = gdk::FileList::from_array(&[gio::File::for_path(path)]);
    gdk::ContentProvider::for_value(&list.to_value())
}

#[derive(Clone)]
struct Clip {
    mtime: SystemTime,
    size: u64,
    path: PathBuf,
}

fn mtime_ns(t: SystemTime) -> u128 {
    t.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
}

impl Win {
    #[allow(clippy::type_complexity)]
    pub(super) fn page_clips(self: &Rc<Self>) -> (gtk::Stack, (Group, gtk::ListBox, gtk::Label, gtk::Label, gtk::Stack)) {
        let (sw, col) = page();
        let group = Group::new("saved clips");
        let refresh = gtk::Button::builder().label("refresh").css_classes(["flat"]).build();
        {
            let w = Rc::downgrade(self);
            refresh.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.refresh_clips();
                }
            });
        }
        group.set_header_suffix(&refresh);
        let folder = gtk::Button::builder().label("folder").css_classes(["flat"]).build();
        {
            let w = Rc::downgrade(self);
            folder.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.open_dir();
                }
            });
        }
        group.set_header_suffix(&folder);
        let list = group.list.clone();
        list.set_activate_on_single_click(true);
        {
            let w = Rc::downgrade(self);
            list.connect_row_activated(move |_, row| {
                if let Some(w) = w.upgrade() {
                    w.open_uri(Path::new(row.widget_name().as_str()));
                }
            });
        }
        col.append(&group.root);
        let more = label("", "dim");
        more.set_margin_top(10);
        more.set_visible(false);
        col.append(&more);

        let empty = label("no clips yet", "dim");
        empty.set_xalign(0.5);
        empty.set_valign(gtk::Align::Center);
        empty.set_vexpand(true);
        let stack = gtk::Stack::new();
        stack.add_named(&sw, Some("list"));
        stack.add_named(&empty, Some("empty"));
        (stack.clone(), (group, list, more, empty, stack))
    }

    fn clip_files(&self) -> Vec<Clip> {
        let d = self.cfg().output_dir();
        let mut out: Vec<Clip> = std::fs::read_dir(&d)
            .map(|r| {
                r.flatten()
                    .filter_map(|e| {
                        let p = e.path();
                        let name = p.file_name()?.to_string_lossy().to_lowercase();
                        if name.starts_with('.') || !(name.ends_with(".mp4") || name.ends_with(".mkv")) {
                            return None;
                        }
                        let m = e.metadata().ok()?;
                        Some(Clip { mtime: m.modified().ok()?, size: m.len(), path: p })
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.sort_by(|a, b| b.mtime.cmp(&a.mtime).then(b.path.cmp(&a.path)));
        out
    }

    pub(super) fn refresh_clips(self: &Rc<Self>) {
        let now = Instant::now();
        if self.last_refresh.get().is_some_and(|t| now.duration_since(t) < Duration::from_millis(500)) {
            return;
        }
        self.last_refresh.set(Some(now));
        self.load_clips(true);
    }

    pub(super) fn load_clips(self: &Rc<Self>, force: bool) {
        let ui = self.ui();
        let d = self.cfg().output_dir();
        let dir_sig = (d.clone(), std::fs::metadata(&d).and_then(|m| m.modified()).ok());
        if self.dir_sig.borrow().as_ref() == Some(&dir_sig) && !force {
            return;
        }
        *self.dir_sig.borrow_mut() = Some(dir_sig);
        let clips = self.clip_files();
        let shown: Vec<Clip> = clips.iter().take(MAX_CLIPS_SHOWN).cloned().collect();
        let sig = format!("{}|{}|{}", d.display(), clips.len(), shown.iter().map(|c| format!("{}:{}:{}", c.path.display(), mtime_ns(c.mtime), c.size)).collect::<Vec<_>>().join(";"));
        if self.clips_sig.borrow().as_deref() == Some(sig.as_str()) && !force {
            return;
        }
        *self.clips_sig.borrow_mut() = Some(sig);
        let total: u64 = clips.iter().map(|c| c.size).sum();
        ui.clips_group.set_description(if clips.is_empty() {
            None
        } else {
            Some(format!("{} clip{} · {}", clips.len(), if clips.len() == 1 { "" } else { "s" }, human_size(total as f64)))
        }
        .as_deref());
        ui.clips_empty.set_label(&format!("no clips yet\n\n{} saves the last {} seconds", pretty(&self.cfg().s("hotkey")), self.cfg().i("seconds")));
        ui.clips_stack.set_visible_child_name(if clips.is_empty() { "empty" } else { "list" });
        while let Some(child) = ui.clips_list.first_child() {
            ui.clips_list.remove(&child);
        }
        let mut rows = std::collections::HashMap::new();
        for c in &shown {
            let key = (c.path.clone(), mtime_ns(c.mtime), c.size);
            let row = self.clip_rows.borrow().get(&key).cloned().unwrap_or_else(|| self.clip_row(c));
            ui.clips_list.append(&row);
            rows.insert(key, row);
        }
        *self.clip_rows.borrow_mut() = rows;
        let hidden = clips.len().saturating_sub(MAX_CLIPS_SHOWN);
        ui.clips_more.set_visible(hidden > 0);
        if hidden > 0 {
            ui.clips_more.set_label(&format!("{hidden} older clip{} in the folder", if hidden == 1 { "" } else { "s" }));
        }
    }

    fn clip_row(self: &Rc<Self>, c: &Clip) -> gtk::ListBoxRow {
        let path = c.path.clone();
        let date = if trim::is_auto_name(&path) { None } else { Some(human_date(c.mtime)) };
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let title = if date.is_some() { stem } else { human_date(c.mtime) };
        let join = |parts: Vec<Option<String>>| parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let size = human_size(c.size as f64);
        let row = Row::new(&title, Some(&join(vec![date.clone(), Some(size.clone())])));
        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).css_classes(["thumb"]).valign(gtk::Align::Center).can_shrink(true).build();
        pic.set_size_request(96, 54);
        pic.set_overflow(gtk::Overflow::Hidden);
        row.add_prefix(&pic);

        let duration = Rc::new(Cell::new(0.0f64));
        {
            let (pic, row, duration, date, size) = (pic.clone(), row.clone(), duration.clone(), date, size);
            self.thumbs.request(&path, move |jpg, dur| {
                if let Some(j) = jpg {
                    pic.set_filename(Some(&j));
                }
                if dur > 0.0 {
                    duration.set(dur);
                    row.set_subtitle(&join(vec![date.clone(), Some(human_time(dur)), Some(size.clone())]));
                }
            });
        }
        let add = |text: &str, tip: &str, f: Box<dyn Fn(&Rc<Win>) + 'static>| {
            let b = button(text, Some(tip));
            b.add_css_class("flat");
            let w = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    f(&w);
                }
            });
            row.add_suffix(&b);
        };
        {
            let (p, d) = (path.clone(), duration.clone());
            add("trim", "Trim", Box::new(move |w| w.trim_clip(&p, d.get())));
        }
        {
            let p = path.clone();
            add("name", "Rename", Box::new(move |w| w.rename_clip(&p)));
        }
        {
            let p = path.clone();
            add("copy", "Copy (paste into Discord, Telegram…)", Box::new(move |w| w.copy_clip(&p)));
        }
        {
            let p = path.clone();
            add("show", "Show in folder", Box::new(move |_| crate::system::show_in_folder(&p)));
        }
        {
            let p = path.clone();
            add("del", "Move to trash", Box::new(move |w| w.trash_clip(&p)));
        }
        let lrow = gtk::ListBoxRow::builder().child(&row.root).activatable(true).build();
        lrow.set_widget_name(&path.to_string_lossy());
        lrow.set_tooltip_text(path.file_name().map(|n| n.to_string_lossy().into_owned()).as_deref());
        let drag = gtk::DragSource::builder().actions(gdk::DragAction::COPY).build();
        {
            let p = path.clone();
            drag.connect_prepare(move |_, _, _| Some(file_provider(&p)));
        }
        {
            let pic = pic.clone();
            drag.connect_drag_begin(move |src, _| {
                let paintable = gtk::WidgetPaintable::new(Some(&pic));
                src.set_icon(Some(&paintable), 0, 0);
            });
        }
        lrow.add_controller(drag);
        lrow
    }

    fn trim_clip(self: &Rc<Self>, path: &Path, dur: f64) {
        let dur = if dur > 0.0 { dur } else { media::duration(path) };
        if dur <= 0.0 {
            self.toast("can't read this clip");
            return;
        }
        let media_file = gtk::MediaFile::for_filename(path);
        let video = gtk::Video::builder().media_stream(&media_file).autoplay(false).loop_(false).vexpand(true).build();
        video.set_size_request(480, 270);

        let group = Group::new("");
        let spin = |title: &str, value: f64| {
            let row = Row::new(title, None);
            let sp = gtk::SpinButton::with_range(0.0, dur, 0.1);
            sp.set_digits(1);
            sp.set_value(value);
            let here = button("here", Some("Use the current position"));
            let (m, s) = (media_file.clone(), sp.clone());
            here.connect_clicked(move |_| s.set_value(m.timestamp() as f64 / 1e6));
            row.add_suffix(&sp);
            row.add_suffix(&here);
            group.add(&row.root);
            sp
        };
        let start = spin("start, s", 0.0);
        let end = spin("end, s", (dur * 10.0).round() / 10.0);
        let del_row = Row::new("delete the original", None);
        let delete = gtk::Switch::builder().valign(gtk::Align::Center).build();
        del_row.add_suffix(&delete);
        group.add(&del_row.root);
        let length = label("", "dim");
        let save = gtk::Button::builder().label("save trimmed copy").css_classes(["big"]).halign(gtk::Align::Center).build();

        let changed = {
            let (start, end, save, length, m) = (start.clone(), end.clone(), save.clone(), length.clone(), media_file.clone());
            move |seek: Option<&gtk::SpinButton>| {
                let (a, b) = (start.value(), end.value());
                let ok = b - a >= 0.5;
                save.set_sensitive(ok);
                length.set_label(&if ok { format!("new length {}", human_time(b - a)) } else { "the end must be after the start".to_string() });
                if let Some(row) = seek {
                    if m.is_prepared() {
                        m.seek((row.value() * 1e6) as i64);
                    }
                }
            }
        };
        let changed = Rc::new(changed);
        {
            let c = changed.clone();
            start.connect_value_changed(move |r| c(Some(r)));
            let c = changed.clone();
            end.connect_value_changed(move |r| c(Some(r)));
        }
        changed(None);

        let bx = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(14).margin_top(12).margin_bottom(18).margin_start(18).margin_end(18).build();
        bx.append(&video);
        bx.append(&group.root);
        bx.append(&length);
        bx.append(&save);
        let dlg = self.dialog("trim", &bx);
        dlg.set_default_size(560, -1);

        {
            let (w, dlg, m, start, end, delete, path) = (Rc::downgrade(self), dlg.clone(), media_file.clone(), start.clone(), end.clone(), delete.clone(), path.to_path_buf());
            save.connect_clicked(move |_| {
                let Some(w) = w.upgrade() else { return };
                let (a, b, rm) = (start.value(), end.value(), delete.is_active());
                m.pause();
                dlg.close();
                w.toast("trimming…");
                let (tx, rx) = std::sync::mpsc::channel();
                let p = path.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(trim::trim(&p, a, b, rm));
                });
                let w = Rc::downgrade(&w);
                glib::timeout_add_local(Duration::from_millis(200), move || match rx.try_recv() {
                    Ok(res) => {
                        if let Some(w) = w.upgrade() {
                            match res {
                                Ok(out) => {
                                    w.toast(&format!("saved {}", out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
                                    w.load_clips(true);
                                }
                                Err(e) => w.toast(&format!("couldn't trim: {e}")),
                            }
                        }
                        glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                    Err(_) => glib::ControlFlow::Break,
                });
            });
        }
        {
            let m = media_file.clone();
            dlg.connect_close_request(move |_| {
                m.pause();
                glib::Propagation::Proceed
            });
        }
        dlg.present();
    }

    fn rename_clip(self: &Rc<Self>, path: &Path) {
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let entry = gtk::Entry::builder().text(stem).width_chars(32).build();
        let ok = button("rename", None);
        let cancel = button("cancel", None);
        let buttons = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
        buttons.append(&cancel);
        buttons.append(&ok);
        let bx = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_top(20).margin_bottom(20).margin_start(24).margin_end(24).build();
        bx.append(&entry);
        bx.append(&buttons);
        let dlg = self.dialog("rename", &bx);
        let apply = {
            let (w, path, e, d) = (Rc::downgrade(self), path.to_path_buf(), entry.clone(), dlg.clone());
            move || {
                d.close();
                let Some(w) = w.upgrade() else { return };
                match trim::rename(&path, e.text().as_str()) {
                    Err(msg) => w.toast(&format!("couldn't rename: {msg}")),
                    Ok(new) if new != path => {
                        w.toast("renamed");
                        w.load_clips(true);
                    }
                    Ok(_) => {}
                }
            }
        };
        let a = apply.clone();
        ok.connect_clicked(move |_| a());
        entry.connect_activate(move |_| apply());
        let d = dlg.clone();
        cancel.connect_clicked(move |_| d.close());
        dlg.present();
        entry.grab_focus();
        entry.select_region(0, -1);
    }

    fn copy_clip(&self, path: &Path) {
        let _ = self.win.clipboard().set_content(Some(&file_provider(path)));
        self.toast("copied, paste it into a chat");
    }

    fn trash_clip(self: &Rc<Self>, path: &Path) {
        match gio::File::for_path(path).trash(gio::Cancellable::NONE) {
            Ok(()) => self.toast("moved to trash"),
            Err(_) => {
                // no trash on this drive (usb stick, tmpfs), offer to delete for good
                let (w, p) = (Rc::downgrade(self), path.to_path_buf());
                self.toast_button("this drive has no trash", "delete", move || {
                    let _ = std::fs::remove_file(&p);
                    if let Some(w) = w.upgrade() {
                        w.load_clips(true);
                    }
                });
            }
        }
        self.load_clips(true);
    }

    pub(super) fn open_uri(&self, path: &Path) {
        let _ = gio::AppInfo::launch_default_for_uri(&gio::File::for_path(path).uri(), gio::AppLaunchContext::NONE);
    }
}
