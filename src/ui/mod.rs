mod clips;
mod media;

use crate::autostart;
use crate::config::{self as C, Config};
use crate::daemon::self_exe;
use crate::hotkey::pretty;
use crate::system as sys;
use gtk::glib::{self, translate::IntoGlib};
use gtk::prelude::*;
use gtk::{gdk, gio};
use gtk4 as gtk;
use serde_json::{json, Value};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

const FPS: &[(i64, &str)] = &[(15, "15"), (20, "20"), (24, "24"), (30, "30"), (60, "60")];
const QUALITY: &[(&str, &str)] = &[("low", "low"), ("balanced", "medium"), ("high", "high"), ("ultra", "max")];
const RESOLUTION: &[(i64, &str)] = &[(0, "original"), (1080, "1080p"), (720, "720p")];
const REC_HEIGHT: &[(i64, &str)] = &[(0, "original"), (1080, "1080p"), (720, "720p"), (540, "540p")];
const THREADS: &[(i64, &str)] = &[(1, "1"), (2, "2"), (4, "4")];
const FORMAT: &[(&str, &str)] = &[("mp4", "mp4"), ("mkv", "mkv")];

const CSS: &str = "
* { border-radius: 0; box-shadow: none; text-shadow: none; -gtk-icon-shadow: none; outline: none; }
window, popover > contents, tooltip, .view, list, row { background: #000; color: #fff; }
window { font-family: monospace; font-size: 10pt; }
tooltip, popover > contents { border: 1px solid #fff; }
.tabs { border-bottom: 1px solid #333; padding: 0 12px; }
.tabs button { background: none; border: none; border-bottom: 2px solid transparent; color: #777; padding: 8px 12px; }
.tabs button:hover { color: #fff; background: none; }
.tabs button:checked { color: #fff; border-bottom-color: #fff; }
.title { color: #777; margin: 20px 0 6px 0; }
.desc, .sub, .dim { color: #777; }
list.rows { border: 1px solid #333; }
list.rows > row { border-bottom: 1px solid #222; padding: 8px 10px; }
list.rows > row:last-child { border-bottom: none; }
list.rows > row:hover { background: #111; }
list.rows > row:disabled { color: #555; }
button { background: #000; color: #fff; border: 1px solid #fff; padding: 3px 10px; min-height: 0; min-width: 0; }
button:hover { background: #fff; color: #000; }
button:disabled { color: #444; border-color: #333; background: #000; }
button.flat { border-color: transparent; }
button.big { padding: 10px 30px; font-weight: bold; }
switch { background: #000; border: 1px solid #555; min-width: 34px; min-height: 14px; padding: 2px; }
switch slider { background: #444; border: none; min-width: 14px; min-height: 14px; margin: 0; }
switch:checked { border-color: #fff; background: #000; }
switch:checked slider { background: #fff; }
switch:disabled { border-color: #333; } switch:disabled slider { background: #222; }
progressbar > trough { background: #000; border: 1px solid #fff; min-height: 8px; min-width: 120px; }
progressbar > trough > progress { background: #fff; min-height: 8px; border: none; }
dropdown > button, spinbutton, entry { background: #000; color: #fff; border: 1px solid #555; }
spinbutton > button { border: none; border-left: 1px solid #555; }
scale > trough { background: #333; min-height: 2px; }
scale > trough > highlight { background: #fff; }
scale > trough > slider { background: #fff; min-width: 10px; min-height: 10px; margin: -4px 0; border: none; }
.thumb { background: #111; }
.toast { background: #fff; color: #000; padding: 6px 12px; margin: 12px; }
.toast button { background: #fff; color: #000; border: 1px solid #000; }
.toast button:hover { background: #000; color: #fff; }
";

pub fn human_size(mut n: f64) -> String {
    for unit in ["B", "KB", "MB", "GB"] {
        if n < 1024.0 || unit == "GB" {
            return if unit == "B" || unit == "KB" { format!("{n:.0} {unit}") } else { format!("{n:.1} {unit}") };
        }
        n /= 1024.0;
    }
    String::new()
}

pub fn human_time(sec: f64) -> String {
    let s = sec.round() as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn tilde(path: &Path) -> String {
    let home = C::home();
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

pub fn human_date(ts: SystemTime) -> String {
    use chrono::{DateTime, Local};
    let d: DateTime<Local> = ts.into();
    let today = Local::now().date_naive();
    if d.date_naive() == today {
        format!("today {}", d.format("%H:%M"))
    } else if d.date_naive() == today.pred_opt().unwrap_or(today) {
        format!("yesterday {}", d.format("%H:%M"))
    } else {
        d.format("%Y-%m-%d %H:%M").to_string()
    }
}

fn spawn_detached(args: &[&str]) {
    let mut c = Command::new(args[0]);
    c.args(&args[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    sys::detach(&mut c);
    if let Ok(mut ch) = c.spawn() {
        std::thread::spawn(move || {
            let _ = ch.wait();
        });
    }
}

fn run_self(args: &[&str]) {
    let exe = self_exe().to_string_lossy().into_owned();
    let mut v = vec![exe.as_str()];
    v.extend_from_slice(args);
    spawn_detached(&v);
}

fn label(text: &str, class: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).css_classes([class]).build()
}

fn button(text: &str, tip: Option<&str>) -> gtk::Button {
    let b = gtk::Button::builder().label(text).valign(gtk::Align::Center).build();
    b.set_tooltip_text(tip);
    b
}

fn page() -> (gtk::ScrolledWindow, gtk::Box) {
    let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).margin_start(24).margin_end(24).margin_bottom(24).build();
    let sw = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&col).build();
    (sw, col)
}

pub struct Group {
    root: gtk::Box,
    header: gtk::Box,
    desc: gtk::Label,
    list: gtk::ListBox,
}

impl Group {
    fn new(title: &str) -> Group {
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        let header = gtk::Box::builder().spacing(6).build();
        let t = label(title, "title");
        t.set_hexpand(true);
        t.set_visible(!title.is_empty());
        header.append(&t);
        root.append(&header);
        let desc = label("", "desc");
        desc.set_margin_bottom(6);
        desc.set_visible(false);
        root.append(&desc);
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["rows"]).build();
        root.append(&list);
        Group { root, header, desc, list }
    }
    fn add(&self, w: &impl IsA<gtk::Widget>) {
        self.list.append(w);
    }
    fn set_description(&self, text: Option<&str>) {
        self.desc.set_label(text.unwrap_or(""));
        self.desc.set_visible(text.is_some());
    }
    fn set_header_suffix(&self, w: &impl IsA<gtk::Widget>) {
        w.set_valign(gtk::Align::End);
        self.header.append(w);
    }
}

#[derive(Clone)]
pub struct Row {
    root: gtk::Box,
    sub: gtk::Label,
    prefix: gtk::Box,
    suffix: gtk::Box,
}

impl Row {
    fn new(title: &str, subtitle: Option<&str>) -> Row {
        let root = gtk::Box::builder().spacing(10).build();
        let prefix = gtk::Box::builder().spacing(10).build();
        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).valign(gtk::Align::Center).build();
        let title = label(title, "row-title");
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let sub = label("", "sub");
        sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text.append(&title);
        text.append(&sub);
        let suffix = gtk::Box::builder().spacing(6).valign(gtk::Align::Center).build();
        root.append(&prefix);
        root.append(&text);
        root.append(&suffix);
        let r = Row { root, sub, prefix, suffix };
        r.set_subtitle(subtitle.unwrap_or(""));
        r
    }
    fn set_subtitle(&self, s: &str) {
        self.sub.set_label(s);
        self.sub.set_visible(!s.is_empty());
    }
    fn add_prefix(&self, w: &impl IsA<gtk::Widget>) {
        self.prefix.append(w);
    }
    fn add_suffix(&self, w: &impl IsA<gtk::Widget>) {
        self.suffix.append(w);
    }
}

enum Ctl {
    Switch(gtk::Switch),
    Combo(gtk::DropDown, Vec<Value>),
    Spin(gtk::SpinButton),
    Scale(gtk::Scale),
}

struct Ui {
    rec_row: Row,
    rec_mark: gtk::Label,
    rec_switch: gtk::Switch,
    buf_row: Row,
    buf_bar: gtk::ProgressBar,
    save_btn: gtk::Button,
    save_hint: gtk::Label,
    rec_btn: gtk::Button,
    rec_hint: gtk::Label,
    out_rows: [gtk::Box; 2],
    mic_rows: [gtk::Box; 2],
    clips_group: Group,
    clips_list: gtk::ListBox,
    clips_more: gtk::Label,
    clips_empty: gtk::Label,
    clips_stack: gtk::Stack,
    dir_row: Row,
    hk_row: Row,
    rk_row: Row,
    auto_switch: gtk::Switch,
}

pub struct Win {
    pub win: gtk::ApplicationWindow,
    toast_box: gtk::Box,
    toast_label: gtk::Label,
    toast_btn: gtk::Button,
    toast_timer: RefCell<Option<glib::SourceId>>,
    toast_cb: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    ui: OnceCell<Ui>,
    cfg: RefCell<Config>,
    first_run: bool,
    conf_mtime: Cell<SystemTime>,
    flush_id: RefCell<Option<glib::SourceId>>,
    dirty: RefCell<HashSet<String>>,
    busy: Cell<bool>,
    ctls: RefCell<HashMap<String, Ctl>>,
    enc_info: sys::Encoders,
    thumbs: media::ThumbLoader,
    clip_rows: RefCell<HashMap<(PathBuf, u128, u64), gtk::ListBoxRow>>,
    clips_sig: RefCell<Option<String>>,
    dir_sig: RefCell<Option<(PathBuf, Option<SystemTime>)>>,
    last_refresh: Cell<Option<Instant>>,
}

fn conf_mtime() -> SystemTime {
    std::fs::metadata(C::conf_path()).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH)
}

impl Win {
    fn new(app: &gtk::Application) -> Rc<Win> {
        let win = gtk::ApplicationWindow::builder().application(app).title(C::APP_NAME).default_width(640).default_height(760).build();
        let toast_box = gtk::Box::builder().spacing(12).css_classes(["toast"]).halign(gtk::Align::Center).valign(gtk::Align::End).visible(false).build();
        let toast_label = gtk::Label::new(None);
        let toast_btn = gtk::Button::builder().visible(false).build();
        toast_box.append(&toast_label);
        toast_box.append(&toast_btn);
        let cfg = Config::load();
        let first_run = !Config::exists();
        let w = Rc::new(Win {
            win,
            toast_box,
            toast_label,
            toast_btn,
            toast_timer: RefCell::new(None),
            toast_cb: Rc::new(RefCell::new(None)),
            ui: OnceCell::new(),
            cfg: RefCell::new(cfg),
            first_run,
            conf_mtime: Cell::new(conf_mtime()),
            flush_id: RefCell::new(None),
            dirty: RefCell::new(HashSet::new()),
            busy: Cell::new(false),
            ctls: RefCell::new(HashMap::new()),
            enc_info: sys::detect_encoders(false),
            thumbs: media::ThumbLoader::new(),
            clip_rows: RefCell::new(HashMap::new()),
            clips_sig: RefCell::new(None),
            dir_sig: RefCell::new(None),
            last_refresh: Cell::new(None),
        });
        w.build();
        w
    }

    fn ui(&self) -> &Ui {
        self.ui.get().expect("window is built")
    }

    fn build(self: &Rc<Self>) {
        let css = gtk::CssProvider::new();
        css.load_from_string(CSS);
        gtk::style_context_add_provider_for_display(&gdk::Display::default().unwrap(), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

        let stack = gtk::Stack::new();
        let (rec_page, rec) = self.page_record();
        let (clips_page, clips) = self.page_clips();
        let (set_page, set) = self.page_settings();
        stack.add_named(&rec_page, Some("record"));
        stack.add_named(&clips_page, Some("clips"));
        stack.add_named(&set_page, Some("settings"));

        let tabs = gtk::Box::builder().css_classes(["tabs"]).build();
        let mut first: Option<gtk::ToggleButton> = None;
        for (name, title) in [("record", "record"), ("clips", "clips"), ("settings", "settings")] {
            let b = gtk::ToggleButton::builder().label(title).build();
            b.set_group(first.as_ref());
            b.set_active(first.is_none());
            let st = stack.clone();
            b.connect_toggled(move |b| {
                if b.is_active() {
                    st.set_visible_child_name(name);
                }
            });
            tabs.append(&b);
            first.get_or_insert(b);
        }
        let spacer = gtk::Box::builder().hexpand(true).build();
        tabs.append(&spacer);
        let log = gtk::Button::builder().label("log").css_classes(["flat"]).tooltip_text("Recorder log").build();
        log.connect_clicked(|_| {
            let p = C::ffmpeg_log();
            if p.exists() {
                let _ = gio::AppInfo::launch_default_for_uri(&gio::File::for_path(&p).uri(), gio::AppLaunchContext::NONE);
            }
        });
        tabs.append(&log);

        let main = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        main.append(&tabs);
        main.append(&stack);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&main));
        overlay.add_overlay(&self.toast_box);
        self.win.set_child(Some(&overlay));
        {
            let (cb, tb, timer_owner) = (self.toast_cb.clone(), self.toast_box.clone(), Rc::downgrade(self));
            self.toast_btn.connect_clicked(move |_| {
                if let Some(f) = cb.borrow_mut().take() {
                    f();
                }
                tb.set_visible(false);
                if let Some(w) = timer_owner.upgrade() {
                    if let Some(id) = w.toast_timer.borrow_mut().take() {
                        id.remove();
                    }
                }
            });
        }

        let ui = Ui {
            rec_row: rec.0,
            rec_mark: rec.1,
            rec_switch: rec.2,
            buf_row: rec.3,
            buf_bar: rec.4,
            save_btn: rec.5,
            save_hint: rec.6,
            rec_btn: rec.7,
            rec_hint: rec.8,
            out_rows: rec.9,
            mic_rows: rec.10,
            clips_group: clips.0,
            clips_list: clips.1,
            clips_more: clips.2,
            clips_empty: clips.3,
            clips_stack: clips.4,
            dir_row: set.0,
            hk_row: set.1,
            rk_row: set.2,
            auto_switch: set.3,
        };
        let _ = self.ui.set(ui);

        self.update_sensitivity();
        if C::daemon_pid().is_some_and(|pid| !crate::same_session(pid)) {
            self.start_daemon("start");
        }
        self.poll();
        {
            let w = Rc::downgrade(self);
            glib::timeout_add_local(Duration::from_millis(1000), move || match w.upgrade() {
                Some(w) => {
                    w.poll();
                    glib::ControlFlow::Continue
                }
                None => glib::ControlFlow::Break,
            });
        }
        if self.first_run {
            let w = Rc::downgrade(self);
            glib::idle_add_local_once(move || {
                if let Some(w) = w.upgrade() {
                    w.first_run_setup();
                }
            });
        }
        let w = Rc::downgrade(self);
        self.win.connect_close_request(move |_| {
            // don't lose a change made right before closing
            if let Some(w) = w.upgrade() {
                if w.flush_id.borrow().is_some() {
                    w.flush();
                }
            }
            glib::Propagation::Proceed
        });
    }

    fn show_toast(&self, text: &str, button: Option<(&str, Box<dyn Fn()>)>) {
        self.toast_label.set_label(text);
        match button {
            Some((l, cb)) => {
                self.toast_btn.set_label(l);
                self.toast_btn.set_visible(true);
                *self.toast_cb.borrow_mut() = Some(cb);
            }
            None => {
                self.toast_btn.set_visible(false);
                *self.toast_cb.borrow_mut() = None;
            }
        }
        self.toast_box.set_visible(true);
        if let Some(id) = self.toast_timer.borrow_mut().take() {
            id.remove();
        }
        let (tb, cb) = (self.toast_box.clone(), self.toast_cb.clone());
        let secs = if self.toast_btn.is_visible() { 8 } else { 3 };
        let timer = self.toast_timer.as_ptr();
        let id = glib::timeout_add_local_once(Duration::from_secs(secs), move || {
            tb.set_visible(false);
            cb.borrow_mut().take();
            unsafe { (*timer).take() };
        });
        *self.toast_timer.borrow_mut() = Some(id);
    }

    pub fn toast(&self, text: &str) {
        self.show_toast(text, None);
    }

    fn toast_button(&self, text: &str, label: &str, cb: impl Fn() + 'static) {
        self.show_toast(text, Some((label, Box::new(cb))));
    }

    fn dialog(&self, title: &str, child: &impl IsA<gtk::Widget>) -> gtk::Window {
        let d = gtk::Window::builder().title(title).transient_for(&self.win).modal(true).resizable(false).child(child).build();
        let esc = gtk::EventControllerKey::new();
        let dd = d.clone();
        esc.connect_key_pressed(move |_, k, _, m| {
            if k == gdk::Key::Escape && m.is_empty() {
                dd.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        d.add_controller(esc);
        d
    }

    fn cfg(&self) -> std::cell::Ref<'_, Config> {
        self.cfg.borrow()
    }

    fn set(self: &Rc<Self>, key: &str, value: Value) {
        if self.busy.get() || self.cfg().get(key) == &value {
            return;
        }
        self.cfg.borrow_mut().set(key, value);
        self.dirty.borrow_mut().insert(key.to_string());
        if let Some(id) = self.flush_id.borrow_mut().take() {
            id.remove();
        }
        let w = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(400), move || {
            if let Some(w) = w.upgrade() {
                *w.flush_id.borrow_mut() = None;
                w.flush_now();
            }
        });
        *self.flush_id.borrow_mut() = Some(id);
        self.update_sensitivity();
    }

    fn flush(&self) {
        if let Some(id) = self.flush_id.borrow_mut().take() {
            id.remove();
        }
        self.flush_now();
    }

    fn flush_now(&self) {
        // only write what changed here, the tray may have changed other keys
        let mut cfg = Config::load();
        for k in self.dirty.borrow_mut().drain() {
            let v = self.cfg().get(&k).clone();
            cfg.set(&k, v);
        }
        let _ = cfg.save();
        *self.cfg.borrow_mut() = cfg;
        self.conf_mtime.set(conf_mtime());
        if let Some(pid) = C::daemon_pid() {
            unsafe { libc::kill(pid, libc::SIGHUP) };
        }
    }

    fn weak_laptop(self: &Rc<Self>) {
        for (k, v) in [("rec_height", json!(720)), ("fps", json!(24)), ("rec_quality", json!("low")), ("seconds", json!(30)), ("encoder", json!("auto")), ("export_height", json!(0))] {
            self.cfg.borrow_mut().set(k, v);
            self.dirty.borrow_mut().insert(k.to_string());
        }
        self.flush();
        self.reload_external();
        self.toast("done, made for a weak laptop");
    }

    fn reload_external(self: &Rc<Self>) {
        *self.cfg.borrow_mut() = Config::load();
        self.busy.set(true);
        for (key, ctl) in self.ctls.borrow().iter() {
            let v = self.cfg().get(key).clone();
            match ctl {
                Ctl::Switch(s) => s.set_active(v.as_bool().unwrap_or(false)),
                Ctl::Combo(d, values) => {
                    if let Some(i) = values.iter().position(|x| *x == v) {
                        d.set_selected(i as u32);
                    }
                }
                Ctl::Spin(s) => s.set_value(v.as_f64().unwrap_or(0.0)),
                Ctl::Scale(s) => s.set_value(v.as_f64().unwrap_or(0.0)),
            }
        }
        self.busy.set(false);
        self.update_sensitivity();
    }

    fn switch(self: &Rc<Self>, title: &str, key: &str, subtitle: Option<&str>) -> gtk::Box {
        let row = Row::new(title, subtitle);
        let sw = gtk::Switch::builder().active(self.cfg().b(key)).valign(gtk::Align::Center).build();
        let (w, k) = (Rc::downgrade(self), key.to_string());
        sw.connect_active_notify(move |s| {
            if let Some(w) = w.upgrade() {
                w.set(&k, json!(s.is_active()));
            }
        });
        row.add_suffix(&sw);
        self.ctls.borrow_mut().insert(key.to_string(), Ctl::Switch(sw));
        row.root
    }

    fn combo(self: &Rc<Self>, title: &str, key: &str, options: Vec<(Value, String)>, subtitle: Option<&str>) -> gtk::Box {
        let (mut values, mut labels): (Vec<Value>, Vec<String>) = options.into_iter().unzip();
        let cur = self.cfg().get(key).clone();
        if !values.contains(&cur) {
            labels.push(cur.as_str().map(String::from).unwrap_or_else(|| cur.to_string()));
            values.push(cur.clone());
        }
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let row = Row::new(title, subtitle);
        let dd = gtk::DropDown::from_strings(&refs);
        dd.set_valign(gtk::Align::Center);
        dd.set_selected(values.iter().position(|v| *v == cur).unwrap_or(0) as u32);
        let (w, k, vals) = (Rc::downgrade(self), key.to_string(), values.clone());
        dd.connect_selected_notify(move |d| {
            if let (Some(w), Some(v)) = (w.upgrade(), vals.get(d.selected() as usize)) {
                w.set(&k, v.clone());
            }
        });
        row.add_suffix(&dd);
        self.ctls.borrow_mut().insert(key.to_string(), Ctl::Combo(dd, values));
        row.root
    }

    fn spin(self: &Rc<Self>, title: &str, subtitle: &str, key: &str, lo: f64, hi: f64, step: f64) -> gtk::Box {
        let row = Row::new(title, Some(subtitle));
        let sp = gtk::SpinButton::with_range(lo, hi, step);
        sp.set_value(self.cfg().f(key));
        sp.set_digits(0);
        sp.set_valign(gtk::Align::Center);
        let (w, k) = (Rc::downgrade(self), key.to_string());
        sp.connect_value_changed(move |s| {
            if let Some(w) = w.upgrade() {
                w.set(&k, json!(s.value() as i64));
            }
        });
        row.add_suffix(&sp);
        self.ctls.borrow_mut().insert(key.to_string(), Ctl::Spin(sp));
        row.root
    }

    fn scale(self: &Rc<Self>, title: &str, key: &str, lo: f64, hi: f64) -> gtk::Box {
        let row = Row::new(title, None);
        let s = gtk::Scale::with_range(gtk::Orientation::Horizontal, lo, hi, 5.0);
        s.set_value(self.cfg().f(key));
        s.set_size_request(200, -1);
        s.set_draw_value(true);
        s.set_value_pos(gtk::PositionType::Left);
        s.set_format_value_func(|_, v| format!("{v:.0}%"));
        s.add_mark(100.0, gtk::PositionType::Bottom, None);
        let (w, k) = (Rc::downgrade(self), key.to_string());
        s.connect_value_changed(move |s| {
            if let Some(w) = w.upgrade() {
                w.set(&k, json!(s.value() as i64));
            }
        });
        row.add_suffix(&s);
        self.ctls.borrow_mut().insert(key.to_string(), Ctl::Scale(s));
        row.root
    }

    #[allow(clippy::type_complexity)]
    fn page_record(
        self: &Rc<Self>,
    ) -> (gtk::ScrolledWindow, (Row, gtk::Label, gtk::Switch, Row, gtk::ProgressBar, gtk::Button, gtk::Label, gtk::Button, gtk::Label, [gtk::Box; 2], [gtk::Box; 2])) {
        let (sw, col) = page();

        let g = Group::new("");
        g.root.set_margin_top(20);
        let rec_row = Row::new("replays", None);
        let rec_mark = label("[ ]", "dim");
        rec_row.add_prefix(&rec_mark);
        let rec_switch = gtk::Switch::builder().valign(gtk::Align::Center).build();
        {
            let w = Rc::downgrade(self);
            rec_switch.connect_active_notify(move |sw| {
                if let Some(w) = w.upgrade() {
                    w.on_rec_switch(sw);
                }
            });
        }
        rec_row.add_suffix(&rec_switch);
        g.add(&rec_row.root);
        let buf_row = Row::new("buffer", None);
        let buf_bar = gtk::ProgressBar::builder().valign(gtk::Align::Center).build();
        buf_row.add_suffix(&buf_bar);
        g.add(&buf_row.root);
        col.append(&g.root);

        let bx = gtk::Box::builder().orientation(gtk::Orientation::Vertical).halign(gtk::Align::Center).spacing(6).margin_top(24).build();
        let save_btn = gtk::Button::builder().label("save replay").css_classes(["big"]).build();
        {
            let w = Rc::downgrade(self);
            save_btn.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    run_self(&["save"]);
                    w.toast("saving…");
                }
            });
        }
        bx.append(&save_btn);
        let save_hint = label("", "dim");
        save_hint.set_xalign(0.5);
        bx.append(&save_hint);
        let rec_btn = gtk::Button::builder().label("start recording").halign(gtk::Align::Center).margin_top(14).build();
        rec_btn.connect_clicked(|_| run_self(&["record"]));
        bx.append(&rec_btn);
        let rec_hint = label("", "dim");
        rec_hint.set_xalign(0.5);
        bx.append(&rec_hint);
        col.append(&bx);

        let g = Group::new("video");
        g.add(&self.spin("length", "seconds kept in memory", "seconds", 10.0, 600.0, 5.0));
        if sys::is_wayland() {
            let row = Row::new("screen", Some("picked in the screen-sharing dialog"));
            let b = button("choose again", None);
            let w = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    crate::wayland::forget_screen();
                    w.start_daemon("restart");
                    w.toast("choose the screen in the dialog");
                }
            });
            row.add_suffix(&b);
            g.add(&row.root);
        } else {
            let mut screens: Vec<(Value, String)> = vec![(json!("all"), "all screens".into())];
            screens.extend(sys::monitors().into_iter().map(|m| (json!(m.name), format!("{} {}x{}", m.name, m.w, m.h))));
            if screens.len() > 2 {
                g.add(&self.combo("screen", "monitor", screens, None));
            }
        }
        let row = Row::new("weak laptop", Some("720p, 24 fps, low quality, last 30 s"));
        let b = button("apply", None);
        let w = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.weak_laptop();
            }
        });
        row.add_suffix(&b);
        g.add(&row.root);
        g.add(&self.combo("size", "rec_height", REC_HEIGHT.iter().map(|(v, l)| (json!(v), l.to_string())).collect(), Some("smaller is lighter and takes less memory")));
        g.add(&self.combo("frame rate", "fps", FPS.iter().map(|(v, l)| (json!(v), l.to_string())).collect(), None));
        g.add(&self.combo("quality", "rec_quality", QUALITY.iter().map(|(v, l)| (json!(v), l.to_string())).collect(), None));
        let mut encs: Vec<(Value, String)> = vec![(json!("auto"), "auto".into())];
        encs.extend(self.enc_info.available.iter().map(|e| (json!(e), sys::encoder_label(e))));
        g.add(&self.combo("encoder", "encoder", encs, None));
        if !sys::is_wayland() {
            g.add(&self.combo("cpu threads", "cpu_threads", THREADS.iter().map(|(v, l)| (json!(v), l.to_string())).collect(), Some("only for the cpu encoder")));
        }
        g.add(&self.switch("cursor", "draw_mouse", None));
        col.append(&g.root);

        let g = Group::new("sound");
        g.add(&self.switch("system sound", "system_audio", Some("what you hear")));
        let mut outs: Vec<(Value, String)> = vec![(json!("@DEFAULT_MONITOR@"), "default".into())];
        outs.extend(sys::audio_outputs().into_iter().map(|(n, l)| (json!(n), l)));
        let out_row = self.combo("output", "system_device", outs, None);
        g.add(&out_row);
        let out_vol = self.scale("volume", "system_volume", 0.0, 200.0);
        g.add(&out_vol);
        g.add(&self.switch("microphone", "mic", None));
        let mut ins: Vec<(Value, String)> = vec![(json!("@DEFAULT_SOURCE@"), "default".into())];
        ins.extend(sys::audio_inputs().into_iter().map(|(n, l)| (json!(n), l)));
        let mic_row = self.combo("input", "mic_device", ins, None);
        g.add(&mic_row);
        let mic_vol = self.scale("volume", "mic_volume", 0.0, 200.0);
        g.add(&mic_vol);
        g.add(&self.switch("clear voice", "clear_voice", Some("evens out the mic and lowers the rest while you talk")));
        col.append(&g.root);
        (sw, (rec_row, rec_mark, rec_switch, buf_row, buf_bar, save_btn, save_hint, rec_btn, rec_hint, [out_row, out_vol], [mic_row, mic_vol]))
    }

    fn page_settings(self: &Rc<Self>) -> (gtk::ScrolledWindow, (Row, Row, Row, gtk::Switch)) {
        let (sw, col) = page();

        let g = Group::new("saving");
        let dir_row = Row::new("folder", Some(&tilde(&self.cfg().output_dir())));
        let open = button("open", None);
        {
            let w = Rc::downgrade(self);
            open.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.open_dir();
                }
            });
        }
        dir_row.add_suffix(&open);
        let change = button("change", None);
        {
            let w = Rc::downgrade(self);
            change.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.pick_folder();
                }
            });
        }
        dir_row.add_suffix(&change);
        g.add(&dir_row.root);
        let name_row = Row::new("file name", None);
        let prefix = gtk::Entry::builder().text(self.cfg().s("file_prefix")).valign(gtk::Align::Center).build();
        {
            let w = Rc::downgrade(self);
            let apply = move |e: &gtk::Entry| {
                if let Some(w) = w.upgrade() {
                    let t = e.text().trim().replace('/', "-");
                    w.set("file_prefix", json!(if t.is_empty() { C::APP_NAME.to_string() } else { t }));
                }
            };
            let a = apply.clone();
            prefix.connect_activate(move |e| a(e));
            let focus = gtk::EventControllerFocus::new();
            let e = prefix.clone();
            focus.connect_leave(move |_| apply(&e));
            prefix.add_controller(focus);
        }
        name_row.add_suffix(&prefix);
        g.add(&name_row.root);
        g.add(&self.combo("format", "container", FORMAT.iter().map(|(v, l)| (json!(v), l.to_string())).collect(), None));
        g.add(&self.combo("resolution", "export_height", RESOLUTION.iter().map(|(v, l)| (json!(v), l.to_string())).collect(), None));
        g.add(&self.combo("quality", "export_quality", QUALITY.iter().map(|(v, l)| (json!(v), l.to_string())).collect(), Some("when the clip is resized")));
        col.append(&g.root);

        let g = Group::new("cleanup");
        g.set_description(Some("the oldest clips go when a limit is reached"));
        g.add(&self.spin("keep clips", "0 = all", "keep_max_clips", 0.0, 9999.0, 1.0));
        g.add(&self.spin("max space, GB", "0 = no limit", "keep_max_gb", 0.0, 2000.0, 1.0));
        col.append(&g.root);

        let g = Group::new("controls");
        let hk_row = self.hotkey_row("replay key", "hotkey", None);
        g.add(&hk_row.root);
        let rk_row = self.hotkey_row("recording key", "record_hotkey", Some("starts and stops a full video"));
        g.add(&rk_row.root);
        g.add(&self.switch("clear the buffer after a replay", "replay_since_last", Some("the next replay only has what came after")));
        g.add(&self.switch("click sound", "click_sound", Some("on a replay and when a recording starts or stops")));
        g.add(&self.switch("notifications", "notifications", None));
        col.append(&g.root);

        let g = Group::new("startup");
        let auto_row = Row::new("start with the computer", None);
        let auto_switch = gtk::Switch::builder().active(autostart::enabled()).valign(gtk::Align::Center).build();
        auto_switch.connect_active_notify(|s| autostart::set_enabled(s.is_active()));
        auto_row.add_suffix(&auto_switch);
        g.add(&auto_row.root);
        g.add(&self.switch("tray icon", "tray", None));
        col.append(&g.root);

        let g = Group::new("updates");
        g.add(&self.switch("check for updates", "check_updates", Some("asks github once in a while")));
        let ver_row = Row::new(&format!("{} {}", C::APP_NAME, C::VERSION), None);
        let ver_btn = button("check", None);
        {
            let (w, r) = (Rc::downgrade(self), ver_row.clone());
            ver_btn.connect_clicked(move |b| {
                if let Some(w) = w.upgrade() {
                    w.on_ver_btn(b, &r);
                }
            });
        }
        ver_row.add_suffix(&ver_btn);
        g.add(&ver_row.root);
        col.append(&g.root);
        let cached = C::read_obj(&C::update_cache());
        if let Some(l) = cached.get("latest").and_then(|l| l.as_str()) {
            show_version(&ver_row, &ver_btn, l);
        }
        (sw, (dir_row, hk_row, rk_row, auto_switch))
    }

    fn update_sensitivity(&self) {
        let Some(ui) = self.ui.get() else { return };
        let cfg = self.cfg();
        for w in &ui.out_rows {
            w.set_sensitive(cfg.b("system_audio"));
        }
        for w in &ui.mic_rows {
            w.set_sensitive(cfg.b("mic"));
        }
        ui.save_hint.set_label(&format!("or {}", pretty(&cfg.s("hotkey"))));
        let rk = cfg.s("record_hotkey");
        ui.rec_hint.set_label(&if rk.is_empty() { String::new() } else { format!("or {}", pretty(&rk)) });
        ui.rec_hint.set_visible(!rk.is_empty());
    }

    fn poll(self: &Rc<Self>) {
        if self.flush_id.borrow().is_none() && conf_mtime() != self.conf_mtime.get() {
            self.conf_mtime.set(conf_mtime());
            self.reload_external();
        }
        let ui = self.ui();
        let pid = C::daemon_pid();
        let st = if pid.is_some() { C::read_obj(&C::statusfile()) } else { Default::default() };
        let state = if pid.is_some() { st.get("state").and_then(|s| s.as_str()).map(String::from) } else { None };
        let replays_off = st.get("replays_off").and_then(|v| v.as_bool()).unwrap_or(false);
        let sv = |k: &str| st.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let fv = |k: &str| st.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
        self.busy.set(true);
        ui.rec_switch.set_active(matches!(state.as_deref(), Some("recording") | Some("starting")) && !replays_off);
        self.busy.set(false);
        let recording = state.as_deref() == Some("recording") && !replays_off;
        ui.rec_mark.set_label(if recording { "[#]" } else { "[ ]" });
        ui.rec_mark.set_css_classes(if recording { &[] } else { &["dim"] });

        let subtitle = if pid.is_none() {
            "off".to_string()
        } else if recording {
            let g: Vec<i64> = st.get("geometry").and_then(|g| g.as_array()).map(|a| a.iter().filter_map(|v| v.as_i64()).collect()).unwrap_or_default();
            let (gw, gh) = if g.len() >= 2 { (g[0], g[1]) } else { (0, 0) };
            let enc = if sv("encoder").is_empty() { String::new() } else { format!(" · {}", sys::encoder_label(&sv("encoder"))) };
            let extra = if st.get("audio_off").and_then(|v| v.as_bool()).unwrap_or(false) { " · no sound" } else { "" };
            format!("{gw}x{gh} · {} fps{enc}{extra}", fv("fps") as i64)
        } else if state.as_deref() == Some("paused") || replays_off {
            "off · turn on to save replays".into()
        } else if state.as_deref() == Some("error") {
            if sv("error").is_empty() { "error".into() } else { sv("error") }
        } else if sv("error").is_empty() {
            "starting…".into()
        } else {
            sv("error")
        };
        ui.rec_row.set_subtitle(&subtitle);

        let secs = if fv("seconds") > 0.0 { fv("seconds") } else { self.cfg().f("seconds") };
        let buffered = if recording { fv("buffered") } else { 0.0 };
        ui.buf_bar.set_fraction(if secs > 0.0 { (buffered / secs).min(1.0) } else { 0.0 });
        ui.buf_row.set_subtitle(&if recording { format!("{buffered:.0}/{secs:.0} s · {:.0} MB in memory", fv("buffer_mb")) } else { "empty".into() });
        ui.save_btn.set_sensitive(recording && buffered >= 1.0);

        let cfg = self.cfg().clone();
        for (key, row, sub) in [("hotkey", &ui.hk_row, ""), ("record_hotkey", &ui.rk_row, "starts and stops a full video")] {
            if pid.is_some() && st.get(key).and_then(|v| v.as_str()) == Some(cfg.s(key).as_str()) {
                if st.get(&format!("{key}_ok")).and_then(|v| v.as_bool()).unwrap_or(false) {
                    row.set_subtitle(sub);
                } else {
                    let e = sv(&format!("{key}_error"));
                    if !matches!(e.as_str(), "" | "starting" | "no hotkey") {
                        row.set_subtitle(&format!("not working: {e}"));
                    }
                }
            }
        }

        let since = if pid.is_some() { st.get("file_recording").and_then(|v| v.as_f64()) } else { None };
        match since {
            Some(since) => {
                let s = (C::now() - since).max(0.0) as i64;
                ui.rec_btn.set_label(&format!("stop recording {}:{:02}", s / 60, s % 60));
            }
            None => ui.rec_btn.set_label("start recording"),
        }
        ui.rec_btn.set_sensitive(since.is_some() || matches!(state.as_deref(), Some("recording") | Some("paused")) || pid.is_none());
        self.load_clips(false);
    }

    fn on_rec_switch(self: &Rc<Self>, sw: &gtk::Switch) {
        if self.busy.get() {
            return;
        }
        let pid = C::daemon_pid();
        let st = if pid.is_some() { C::read_obj(&C::statusfile()) } else { Default::default() };
        if sw.is_active() {
            match pid {
                None => self.start_daemon("start"),
                Some(_) if st.get("state").and_then(|s| s.as_str()) == Some("error") => self.start_daemon("restart"),
                Some(pid) if st.get("replays_off").and_then(|v| v.as_bool()).unwrap_or(false) => crate::request(pid, "resume"),
                Some(_) => {}
            }
        } else if let Some(pid) = pid {
            crate::request(pid, "pause");
        }
    }

    fn start_daemon(&self, cmd: &str) {
        self.flush();
        run_self(&[cmd]);
    }

    fn open_dir(&self) {
        let d = self.cfg().output_dir();
        let _ = std::fs::create_dir_all(&d);
        let _ = gio::AppInfo::launch_default_for_uri(&gio::File::for_path(&d).uri(), gio::AppLaunchContext::NONE);
    }

    fn pick_folder(self: &Rc<Self>) {
        let dlg = gtk::FileDialog::builder().title("folder").build();
        dlg.set_initial_folder(Some(&gio::File::for_path(self.cfg().output_dir())));
        let w = Rc::downgrade(self);
        dlg.select_folder(Some(&self.win), gio::Cancellable::NONE, move |res| {
            let (Ok(f), Some(w)) = (res, w.upgrade()) else { return };
            if let Some(p) = f.path() {
                w.set("output_dir", json!(p.to_string_lossy()));
                w.ui().dir_row.set_subtitle(&tilde(&p));
                w.load_clips(true);
            }
        });
    }

    fn hotkey_row(self: &Rc<Self>, title: &str, key: &str, subtitle: Option<&str>) -> Row {
        let row = Row::new(title, subtitle);
        let cur = self.cfg().s(key);
        let value = label(&if cur.is_empty() { "none".to_string() } else { pretty(&cur) }, "dim");
        value.set_valign(gtk::Align::Center);
        row.add_suffix(&value);
        let b = button("change", None);
        let (w, k, v, r, sub) = (Rc::downgrade(self), key.to_string(), value.clone(), row.clone(), subtitle.map(String::from));
        b.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.change_hotkey(&k, &v, &r, sub.as_deref());
            }
        });
        row.add_suffix(&b);
        row
    }

    fn change_hotkey(self: &Rc<Self>, key: &str, value: &gtk::Label, row: &Row, subtitle: Option<&str>) {
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_top(20).margin_bottom(20).margin_start(24).margin_end(24).build();
        body.append(&label("press a new key", "row-title"));
        let hint = label("esc to cancel", "dim");
        body.append(&hint);
        let dlg = self.dialog("hotkey", &body);
        dlg.set_default_size(320, -1);
        let ctl = gtk::EventControllerKey::new();
        ctl.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (w, key, value, row, subtitle, d) = (Rc::downgrade(self), key.to_string(), value.clone(), row.clone(), subtitle.map(String::from), dlg.clone());
        ctl.connect_key_pressed(move |_, keyval, code, state| {
            let Some(w) = w.upgrade() else { return glib::Propagation::Proceed };
            let mods = state & gtk::accelerator_get_default_mod_mask();
            // read the key in the first (latin) layout so Alt+Я is saved as Alt+Z
            let mut keyval = keyval;
            if let Some((base, ..)) = WidgetExt::display(&w.win).translate_key(code, gdk::ModifierType::empty(), 0) {
                if base.into_glib() != 0 {
                    keyval = base;
                }
            }
            let name = keyval.name().map(|n| n.to_string()).unwrap_or_default();
            const MODIFIER_KEYS: &[&str] = &[
                "Shift_L", "Shift_R", "Control_L", "Control_R", "Alt_L", "Alt_R", "Super_L", "Super_R", "Meta_L", "Meta_R", "ISO_Level3_Shift", "Caps_Lock",
                "Num_Lock", "Hyper_L", "Hyper_R",
            ];
            const SOLO_KEYS: &[&str] = &["Pause", "Scroll_Lock", "Print", "Insert"];
            if MODIFIER_KEYS.contains(&name.as_str()) {
                return glib::Propagation::Stop;
            }
            if keyval == gdk::Key::Escape && mods.is_empty() {
                d.close();
                return glib::Propagation::Stop;
            }
            let is_f = name.starts_with('F') && name.len() > 1 && name[1..].chars().all(|c| c.is_ascii_digit());
            if mods.is_empty() && !SOLO_KEYS.contains(&name.as_str()) && !is_f {
                hint.set_label("use it with ctrl, alt, shift or super");
                return glib::Propagation::Stop;
            }
            let accel = gtk::accelerator_name(keyval.to_lower(), mods).to_string();
            let other = if key == "hotkey" { "record_hotkey" } else { "hotkey" };
            if accel == w.cfg().s(other) {
                hint.set_label("that key is taken by the other action");
                return glib::Propagation::Stop;
            }
            w.set(&key, json!(accel));
            value.set_label(&pretty(&accel));
            row.set_subtitle(subtitle.as_deref().unwrap_or(""));
            d.close();
            glib::Propagation::Stop
        });
        dlg.add_controller(ctl);
        dlg.present();
    }

    fn on_ver_btn(self: &Rc<Self>, b: &gtk::Button, row: &Row) {
        if b.label().as_deref() == Some("update") {
            if !sys::run_update() {
                self.toast(&format!("run in a terminal: {}", C::install_cmd()));
            }
            return;
        }
        b.set_sensitive(false);
        row.set_subtitle("checking…");
        let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
        std::thread::spawn(move || {
            let latest = sys::latest_version();
            if let Some(l) = &latest {
                C::update_json(&C::update_cache(), json!({"time": C::now(), "latest": l}));
            }
            let _ = tx.send(latest);
        });
        let (b, row) = (b.clone(), row.clone());
        glib::timeout_add_local(Duration::from_millis(150), move || match rx.try_recv() {
            Ok(latest) => {
                b.set_sensitive(true);
                match latest {
                    Some(l) => show_version(&row, &b, &l),
                    None => row.set_subtitle("couldn't check, offline?"),
                }
                glib::ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(_) => glib::ControlFlow::Break,
        });
    }

    fn first_run_setup(self: &Rc<Self>) {
        let _ = self.cfg().save();
        self.conf_mtime.set(conf_mtime());
        autostart::set_enabled(true);
        self.ui().auto_switch.set_active(true);
        if C::daemon_pid().is_none() {
            self.start_daemon("start");
        }
        self.toast(&format!("replays are on. {} saves one", pretty(&self.cfg().s("hotkey"))));
    }
}

fn show_version(row: &Row, b: &gtk::Button, latest: &str) {
    if sys::is_newer(latest) {
        row.set_subtitle(&format!("{latest} is out"));
        b.set_label("update");
    } else {
        row.set_subtitle("up to date");
        b.set_label("check");
    }
}

fn float_on_i3() {
    // i3 would tile the window across the screen, float it
    spawn_detached(&["i3-msg", &format!("[title=\"^{}$\"] floating enable, move position center", C::APP_NAME)]);
}

pub fn main() -> i32 {
    glib::set_prgname(Some("drzreplay"));
    glib::set_application_name(C::APP_NAME);
    let mut flags = gio::ApplicationFlags::empty();
    if std::env::var_os("DRZREPLAY_NON_UNIQUE").is_some() {
        flags |= gio::ApplicationFlags::NON_UNIQUE;
    }
    let app = gtk::Application::builder().application_id(C::APP_ID).flags(flags).build();
    let window: Rc<RefCell<Option<Rc<Win>>>> = Rc::new(RefCell::new(None));

    app.connect_startup(|app| {
        if let Some(s) = gtk::Settings::default() {
            s.set_gtk_application_prefer_dark_theme(true);
        }
        if let Some(d) = gdk::Display::default() {
            gtk::IconTheme::for_display(&d).add_search_path(C::assets_dir().join("icons"));
        }
        gtk::Window::set_default_icon_name("drzreplay");
        app.set_accels_for_action("window.close", &["<Control>w", "<Control>q"]);
    });
    {
        let window = window.clone();
        app.connect_activate(move |app| {
            if window.borrow().is_none() {
                let w = Win::new(app);
                if autostart::is_i3() {
                    w.win.connect_map(|_| {
                        glib::timeout_add_local_once(Duration::from_millis(150), float_on_i3);
                    });
                }
                *window.borrow_mut() = Some(w);
            }
            if let Some(w) = window.borrow().as_ref() {
                w.win.present();
            }
        });
    }
    let code = app.run_with_args::<&str>(&[]);
    code.value()
}
