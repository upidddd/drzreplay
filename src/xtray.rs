use crate::tray::{Act, View};
use std::os::unix::io::AsRawFd;
use std::sync::mpsc::{channel, Receiver, Sender};
use x11rb::connection::Connection;
use x11rb::protocol::render::{self, ConnectionExt as _, PictOp, Pictformat};
use x11rb::protocol::xproto::{ConnectionExt as _, *};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::CURRENT_TIME;

const LOGO: [&str; 8] = ["######..", "##..###.", "##...##.", "##...##.", "##...##.", "##...##.", "##..###.", "######.."];
const LOGO_GRID: u16 = 12;

pub struct XTray {
    tx: Sender<View>,
}

impl XTray {
    pub fn update(&self, v: View) {
        let _ = self.tx.send(v);
    }
}

pub fn spawn(acts: Sender<Act>, view: View) -> Result<XTray, String> {
    let (conn, screen) = RustConnection::connect(None).map_err(|e| e.to_string())?;
    let sel = intern(&conn, &format!("_NET_SYSTEM_TRAY_S{screen}"))?;
    let owner = conn.get_selection_owner(sel).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?.owner;
    if owner == x11rb::NONE {
        return Err("no system tray on this desktop".into());
    }
    let (tx, rx) = channel::<View>();
    let (ready_tx, ready_rx) = channel::<Result<(), String>>();
    std::thread::spawn(move || {
        let mut t = match Tray::new(conn, screen, owner, acts, view) {
            Ok(t) => {
                let _ = ready_tx.send(Ok(()));
                t
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
                return;
            }
        };
        t.run(rx);
    });
    ready_rx.recv().map_err(|e| e.to_string())??;
    Ok(XTray { tx })
}

fn intern(conn: &RustConnection, name: &str) -> Result<Atom, String> {
    Ok(conn.intern_atom(false, name.as_bytes()).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?.atom)
}

enum Item {
    Entry { label: String, enabled: bool, act: Act },
    Separator,
}

fn menu_items(v: &View) -> Vec<Item> {
    let e = |label: &str, enabled: bool, act: Act| Item::Entry { label: label.to_string(), enabled, act };
    let mut items = vec![];
    if let Some(l) = &v.update_label {
        items.push(e(l, true, Act::Update));
        items.push(Item::Separator);
    }
    items.extend([
        e(&v.save_label, v.save_enabled, Act::Save),
        e(&v.record_label, v.record_enabled, Act::ToggleRecord),
        Item::Separator,
        e(&v.pause_label, true, Act::TogglePause),
        Item::Separator,
        e("Open folder", true, Act::OpenFolder),
        e("Settings", true, Act::OpenSettings),
        Item::Separator,
        e("Restart", true, Act::Restart),
        e("Quit", true, Act::Quit),
    ]);
    items
}

const BLACK: u32 = 0x000000;
const WHITE: u32 = 0xffffff;
const GREY: u32 = 0x777777;
const SEP: i32 = 9;
const PAD_X: i32 = 12;

struct Menu {
    win: Window,
    gc: Gcontext,
    items: Vec<Item>,
    rows: Vec<(i32, i32)>,
    hover: Option<usize>,
    h: i32,
    w: i32,
}

struct Tray {
    conn: RustConnection,
    screen: usize,
    acts: Sender<Act>,
    view: View,
    win: Window,
    size: (u16, u16),
    src_fmt: Pictformat,
    dst_fmt: Pictformat,
    menu: Option<Menu>,
    font: Font,
    font_w: i32,
    font_ascent: i32,
    font_h: i32,
    screen_size: (i32, i32),
}

impl Tray {
    fn new(conn: RustConnection, screen: usize, owner: Window, acts: Sender<Act>, view: View) -> Result<Tray, String> {
        let e = |e: &dyn std::fmt::Display| e.to_string();
        let (root, root_visual, root_depth, sw, sh) = {
            let s = &conn.setup().roots[screen];
            (s.root, s.root_visual, s.root_depth, s.width_in_pixels as i32, s.height_in_pixels as i32)
        };
        // the tray may want a 32-bit visual, a window of another depth can't be moved into it
        let vis_atom = intern(&conn, "_NET_SYSTEM_TRAY_VISUAL")?;
        let wanted: Option<u32> = conn
            .get_property(false, owner, vis_atom, AtomEnum::VISUALID, 0, 1)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().and_then(|mut v| v.next()));
        let alpha = wanted.filter(|v| *v != root_visual).and_then(|v| {
            conn.setup().roots[screen].allowed_depths.iter().find(|d| d.depth == 32 && d.visuals.iter().any(|x| x.visual_id == v)).map(|_| v)
        });
        let win = conn.generate_id().map_err(|x| e(&x))?;
        let events = EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::STRUCTURE_NOTIFY;
        let icon_visual = if let Some(v) = alpha {
            let cmap = conn.generate_id().map_err(|x| e(&x))?;
            conn.create_colormap(ColormapAlloc::NONE, cmap, root, v).map_err(|x| e(&x))?;
            conn.create_window(32, win, root, 0, 0, 24, 24, 0, WindowClass::INPUT_OUTPUT, v, &CreateWindowAux::new().colormap(cmap).border_pixel(0).background_pixel(0).event_mask(events))
                .map_err(|x| e(&x))?;
            v
        } else {
            conn.create_window(
                root_depth,
                win,
                root,
                0,
                0,
                24,
                24,
                0,
                WindowClass::INPUT_OUTPUT,
                root_visual,
                &CreateWindowAux::new().background_pixmap(BackPixmap::PARENT_RELATIVE).event_mask(events),
            )
            .map_err(|x| e(&x))?;
            root_visual
        };
        let name = b"DrzReplay";
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, name).map_err(|x| e(&x))?;
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"drzreplay\0drzreplay\0").map_err(|x| e(&x))?;
        let xembed_info = intern(&conn, "_XEMBED_INFO")?;
        conn.change_property32(PropMode::REPLACE, win, xembed_info, xembed_info, &[0, 1]).map_err(|x| e(&x))?;
        let opcode = intern(&conn, "_NET_SYSTEM_TRAY_OPCODE")?;
        let msg = ClientMessageEvent::new(32, owner, opcode, [CURRENT_TIME, 0, win, 0, 0]); // 0 = request dock
        conn.send_event(false, owner, EventMask::NO_EVENT, msg).map_err(|x| e(&x))?;

        let formats = conn.render_query_pict_formats().map_err(|x| e(&x))?.reply().map_err(|x| e(&x))?;
        let dst_fmt = formats
            .screens
            .get(screen)
            .and_then(|s| s.depths.iter().flat_map(|d| d.visuals.iter()).find(|v| v.visual == icon_visual))
            .map(|v| v.format)
            .ok_or("no picture format")?;
        let src_fmt = formats
            .formats
            .iter()
            .find(|f| f.depth == 32 && f.type_ == render::PictType::DIRECT && f.direct.alpha_mask == 255 && f.direct.alpha_shift == 24 && f.direct.red_shift == 16)
            .map(|f| f.id)
            .ok_or("no ARGB picture format")?;
        let font = conn.generate_id().map_err(|x| e(&x))?;
        conn.open_font(font, b"fixed").map_err(|x| e(&x))?;
        let fi = conn.query_font(font).map_err(|x| e(&x))?.reply().map_err(|x| e(&x))?;
        let t = Tray {
            conn,
            screen,
            acts,
            view,
            win,
            size: (24, 24),
            src_fmt,
            dst_fmt,
            menu: None,
            font,
            font_w: fi.max_bounds.character_width.max(1) as i32,
            font_ascent: fi.font_ascent as i32,
            font_h: (fi.font_ascent + fi.font_descent) as i32,
            screen_size: (sw, sh),
        };
        if std::env::var_os("DRZREPLAY_DEBUG").is_some() {
            eprintln!("xtray: window {win:#x} visual {icon_visual:#x} manager {owner:#x} wanted {wanted:?}");
        }
        // don't map it here: the tray maps it once embedded, otherwise the wm takes it as a normal window
        t.conn.flush().map_err(|x| e(&x))?;
        Ok(t)
    }

    fn draw_icon(&self) {
        let (w, h) = (self.size.0.max(1), self.size.1.max(1));
        let side = w.min(h);
        let scale = (side / LOGO_GRID).max(1);
        let n = LOGO_GRID * scale;
        let fg: [u8; 4] = if self.view.recording { [255, 255, 255, 255] } else { [0x66, 0x66, 0x66, 255] };
        // premultiplied BGRA, what xrender expects
        let mut data = vec![0u8; n as usize * n as usize * 4];
        for (i, p) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = ((i % n as usize) / scale as usize, (i / n as usize) / scale as usize);
            let on = y >= 2 && x >= 3 && LOGO.get(y - 2).and_then(|r| r.as_bytes().get(x - 3)) == Some(&b'#');
            p.copy_from_slice(if on { &fg } else { &[0, 0, 0, 255] });
        }
        let c = &self.conn;
        let (Ok(pm), Ok(src), Ok(dst), Ok(gc)) = (c.generate_id(), c.generate_id(), c.generate_id(), c.generate_id()) else { return };
        let root = c.setup().roots[self.screen].root;
        let _ = c.create_pixmap(32, pm, root, n, n);
        let _ = c.create_gc(gc, pm, &CreateGCAux::new());
        let _ = c.put_image(ImageFormat::Z_PIXMAP, pm, gc, n, n, 0, 0, 0, 32, &data);
        let _ = c.render_create_picture(src, pm, self.src_fmt, &Default::default());
        let _ = c.render_create_picture(dst, self.win, self.dst_fmt, &Default::default());
        let _ = c.clear_area(false, self.win, 0, 0, 0, 0);
        let (ox, oy) = (((w - n.min(w)) / 2) as i16, ((h - n.min(h)) / 2) as i16);
        let _ = c.render_composite(PictOp::OVER, src, x11rb::NONE, dst, 0, 0, 0, 0, ox, oy, n, n);
        let _ = c.render_free_picture(src);
        let _ = c.render_free_picture(dst);
        let _ = c.free_gc(gc);
        let _ = c.free_pixmap(pm);
        let _ = c.flush();
    }

    fn open_menu(&mut self, px: i32, py: i32) {
        self.close_menu();
        let items = menu_items(&self.view);
        let row = self.font_h + 10;
        let mut rows = vec![];
        let mut y = 1;
        for it in &items {
            let h = if matches!(it, Item::Separator) { SEP } else { row };
            rows.push((y, h));
            y += h;
        }
        let h = y + 1;
        let (sw, sh) = self.screen_size;
        let widest = items.iter().filter_map(|i| if let Item::Entry { label, .. } = i { Some(label.chars().count() as i32) } else { None }).max().unwrap_or(0);
        let wd = widest * self.font_w + 2 * PAD_X + 2;
        let x = (px - wd / 2).clamp(0, (sw - wd).max(0));
        let yy = if py + h > sh { (py - h).max(0) } else { py };
        let c = &self.conn;
        let s = &c.setup().roots[self.screen];
        let (Ok(win), Ok(gc)) = (c.generate_id(), c.generate_id()) else { return };
        let ok = c
            .create_window(
                s.root_depth,
                win,
                s.root,
                x as i16,
                yy as i16,
                wd as u16,
                h as u16,
                0,
                WindowClass::INPUT_OUTPUT,
                s.root_visual,
                &CreateWindowAux::new()
                    .override_redirect(1)
                    .background_pixel(BLACK)
                    .event_mask(EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION | EventMask::KEY_PRESS | EventMask::LEAVE_WINDOW),
            )
            .is_ok();
        if !ok {
            return;
        }
        let _ = c.create_gc(gc, win, &CreateGCAux::new().font(self.font).graphics_exposures(0));
        let _ = c.map_window(win);
        let _ = c.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
        let _ = c.grab_pointer(true, win, EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION, GrabMode::ASYNC, GrabMode::ASYNC, x11rb::NONE, x11rb::NONE, CURRENT_TIME);
        let _ = c.grab_keyboard(true, win, CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC);
        let _ = c.flush();
        self.menu = Some(Menu { win, gc, items, rows, hover: None, h, w: wd });
        self.draw_menu();
    }

    fn close_menu(&mut self) {
        if let Some(m) = self.menu.take() {
            let c = &self.conn;
            let _ = c.ungrab_pointer(CURRENT_TIME);
            let _ = c.ungrab_keyboard(CURRENT_TIME);
            let _ = c.free_gc(m.gc);
            let _ = c.destroy_window(m.win);
            let _ = c.flush();
        }
    }

    fn draw_menu(&self) {
        let Some(m) = &self.menu else { return };
        let c = &self.conn;
        let fill = |color: u32, r: Rectangle| {
            let _ = c.change_gc(m.gc, &ChangeGCAux::new().foreground(color));
            let _ = c.poly_fill_rectangle(m.win, m.gc, &[r]);
        };
        let rect = |x: i32, y: i32, w: i32, h: i32| Rectangle { x: x as i16, y: y as i16, width: w.max(0) as u16, height: h.max(0) as u16 };
        fill(WHITE, rect(0, 0, m.w, m.h));
        fill(BLACK, rect(1, 1, m.w - 2, m.h - 2));
        for (i, (it, (top, h))) in m.items.iter().zip(&m.rows).enumerate() {
            match it {
                Item::Separator => fill(GREY, rect(1, top + h / 2, m.w - 2, 1)),
                Item::Entry { label, enabled, .. } => {
                    let hover = m.hover == Some(i) && *enabled;
                    if hover {
                        fill(WHITE, rect(1, *top, m.w - 2, *h));
                    }
                    let fg = if hover { BLACK } else if *enabled { WHITE } else { GREY };
                    let _ = c.change_gc(m.gc, &ChangeGCAux::new().foreground(fg).background(if hover { WHITE } else { BLACK }));
                    let base = top + (h - self.font_h) / 2 + self.font_ascent;
                    let text: Vec<u8> = label.chars().map(|ch| if ch.is_ascii() { ch as u8 } else { b'?' }).collect();
                    let _ = c.image_text8(m.win, m.gc, PAD_X as i16, base as i16, &text);
                }
            }
        }
        let _ = c.flush();
    }

    fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        let m = self.menu.as_ref()?;
        if x < 0 || x >= m.w {
            return None;
        }
        m.rows.iter().position(|(t, h)| y >= *t && y < t + h).filter(|i| matches!(m.items[*i], Item::Entry { enabled: true, .. }))
    }

    fn handle(&mut self, ev: Event) -> bool {
        if std::env::var_os("DRZREPLAY_DEBUG").is_some() {
            match &ev {
                Event::ReparentNotify(e) => eprintln!("reparent window={:#x} parent={:#x} at {},{}", e.window, e.parent, e.x, e.y),
                Event::ConfigureNotify(e) => eprintln!("configure {:#x} {}x{} at {},{}", e.window, e.width, e.height, e.x, e.y),
                Event::ClientMessage(e) => {
                    let name = self.conn.get_atom_name(e.type_).ok().and_then(|c| c.reply().ok()).map(|r| String::from_utf8_lossy(&r.name).into_owned());
                    eprintln!("client message {:?} {:?}", name, e.data.as_data32());
                }
                Event::MapNotify(e) => eprintln!("map {:#x}", e.window),
                Event::UnmapNotify(e) => eprintln!("unmap {:#x}", e.window),
                other => eprintln!("event {:?}", std::mem::discriminant(other)),
            }
        }
        match ev {
            Event::Expose(e) if e.window == self.win => self.draw_icon(),
            Event::Expose(e) if self.menu.as_ref().is_some_and(|m| m.win == e.window) => self.draw_menu(),
            Event::ConfigureNotify(e) if e.window == self.win => {
                self.size = (e.width, e.height);
                self.draw_icon();
            }
            Event::ButtonPress(e) if e.event == self.win && self.menu.is_some() => self.close_menu(),
            Event::ButtonPress(e) if e.event == self.win => match e.detail {
                1 | 2 => {
                    let _ = self.acts.send(Act::Save);
                }
                3 => self.open_menu(e.root_x as i32, e.root_y as i32),
                _ => {}
            },
            Event::MotionNotify(e) if self.menu.is_some() => {
                let h = self.item_at(e.event_x as i32, e.event_y as i32);
                if self.menu.as_ref().unwrap().hover != h {
                    self.menu.as_mut().unwrap().hover = h;
                    self.draw_menu();
                }
            }
            Event::ButtonPress(e) if self.menu.is_some() => {
                let (x, y) = (e.event_x as i32, e.event_y as i32);
                if let Some(i) = self.item_at(x, y) {
                    if let Item::Entry { act, .. } = &self.menu.as_ref().unwrap().items[i] {
                        let _ = self.acts.send(*act);
                    }
                    self.close_menu();
                } else if x < 0 || y < 0 || x >= self.menu.as_ref().unwrap().w || y >= self.menu.as_ref().unwrap().h {
                    self.close_menu();
                }
            }
            Event::KeyPress(_) if self.menu.is_some() => self.close_menu(),
            Event::DestroyNotify(e) if e.window == self.win => return false,
            _ => {}
        }
        true
    }

    fn run(&mut self, rx: Receiver<View>) {
        let fd = self.conn.stream().as_raw_fd();
        loop {
            let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            unsafe { libc::poll(&mut p, 1, 200) };
            while let Ok(Some(ev)) = self.conn.poll_for_event() {
                if !self.handle(ev) {
                    return;
                }
            }
            let mut latest = None;
            loop {
                match rx.try_recv() {
                    Ok(v) => latest = Some(v),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(_) => {
                        self.close_menu();
                        let _ = self.conn.destroy_window(self.win);
                        let _ = self.conn.flush();
                        return;
                    }
                }
            }
            if let Some(v) = latest {
                let icon_changed = v.recording != self.view.recording;
                self.view = v;
                if icon_changed {
                    self.draw_icon();
                }
                if self.menu.is_some() {
                    self.draw_menu();
                }
            }
        }
    }
}
