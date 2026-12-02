//! Couchfin — remote-first Jellyfin front-end (Slint UI + external mpv).
//!
//! Threading model: Slint owns the main thread and all `!Send` models. Network + JPEG
//! decoding run on a tokio runtime; results hop back with `slint::invoke_from_event_loop`
//! and are applied to the single `App` stored in a thread-local.

#![allow(clippy::needless_range_loop)] // windowed models index parallel collections by position

mod api;
mod player;

use api::{Item, Jellyfin, Shelf as ApiShelf};
use slint::{Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::Semaphore;

slint::include_modules!();

// ----- layout constants (must match ui/app.slint) -----------------------------------------
const SCREEN_W: f32 = 1280.0;
const MARGIN: f32 = 48.0;
const GAP: f32 = 18.0;
const WIDE_W: f32 = 288.0;
const POSTER_W: f32 = 168.0;
const SHELF_H_WIDE: f32 = 162.0 + 46.0 + 44.0 + 12.0;
const SHELF_H_POSTER: f32 = 252.0 + 46.0 + 44.0 + 12.0;
const GRID_COLS: usize = 6;
const GRID_ROW_H: f32 = 252.0 + 46.0 + 24.0;
const EP_ROW_H: f32 = 158.0;

static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
static IMG_SEM: OnceLock<Arc<Semaphore>> = OnceLock::new();

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app(f: impl FnOnce(&mut App)) {
    APP.with(|a| {
        if let Some(app) = a.borrow_mut().as_mut() {
            f(app)
        }
    });
}

/// Run `fut` on tokio, then `then(app, result)` back on the UI thread.
fn spawn<T: Send + 'static>(
    fut: impl std::future::Future<Output = T> + Send + 'static,
    then: impl FnOnce(&mut App, T) + Send + 'static,
) {
    RT.get().unwrap().spawn(async move {
        let r = fut.await;
        let _ = slint::invoke_from_event_loop(move || with_app(|a| then(a, r)));
    });
}

// ----- navigation state ----------------------------------------------------------------------
#[derive(Clone)]
#[allow(clippy::large_enum_variant)] // one Page lives at a time; boxing buys nothing
enum Page {
    Home,
    Grid { title: String, items: Vec<Item>, focus: usize },
    Series { series: Item, seasons: Vec<Item>, season: usize, eps: Vec<Item>, ep: usize, pane: u8 },
}

#[derive(Clone, Copy, PartialEq)]
enum ImgSlot {
    Shelf(usize, usize),
    Grid(usize),
    Episode(usize),
    Backdrop,
    Chooser,
}

struct Chooser {
    item: Item,
    options: Vec<(String, ChooserAction)>,
    focus: usize,
}

#[derive(Clone)]
enum ChooserAction {
    Play { resume: bool },
    OpenSeries(String),
    Close,
}

struct App {
    ui: AppWindow,
    api: Jellyfin,
    epoch: u64, // bumps on every page render; stale image results are dropped
    stack: Vec<Page>,
    page: Page,
    // home
    shelves: Vec<ApiShelf>,
    shelf_cols: Vec<usize>,
    focus_row: usize,
    shelf_models: Vec<Rc<VecModel<Card>>>,
    shelves_model: Rc<VecModel<Shelf>>,
    // windowed list models
    grid_model: Rc<VecModel<Card>>,
    grid_window: (usize, usize),
    ep_model: Rc<VecModel<Card>>,
    ep_window: (usize, usize),
    season_model: Rc<VecModel<Card>>,
    // images
    images: HashMap<String, Image>,
    inflight: HashMap<String, Vec<(u64, ImgSlot, usize)>>,
    chooser: Option<Chooser>,
    playing: bool,
    fullscreen: bool,
    status_timer: slint::Timer,
}

fn fmt_time(sec: f64) -> String {
    let s = sec as i64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl App {
    fn card(&self, it: &Item, pos: usize) -> Card {
        let img = self.images.get(&it.image).cloned();
        Card {
            id: it.id.clone().into(),
            title: it.title.clone().into(),
            subtitle: it.subtitle.clone().into(),
            has_img: img.is_some(),
            img: img.unwrap_or_default(),
            progress: it.progress,
            played: it.played,
            unplayed: it.unplayed,
            pos: pos as i32,
        }
    }

    fn status(&mut self, msg: impl Into<SharedString>) {
        let msg = msg.into();
        eprintln!("[status] {msg}");
        self.ui.set_status(msg);
        let weak = self.ui.as_weak();
        self.status_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(4), move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_status("".into());
            }
        });
    }

    // ---------------------------------------------------------------- images
    fn want_image(&mut self, url: &str, slot: ImgSlot, idx_hint: usize) {
        if url.is_empty() {
            return;
        }
        if let Some(img) = self.images.get(url).cloned() {
            self.apply_image(slot, idx_hint, url, img);
            return;
        }
        let epoch = self.epoch;
        let entry = self.inflight.entry(url.to_string()).or_default();
        let first = entry.is_empty();
        entry.push((epoch, slot, idx_hint));
        if !first {
            return;
        }
        let api = self.api.clone();
        let url_s = url.to_string();
        spawn(
            async move {
                let _permit = IMG_SEM.get().unwrap().clone().acquire_owned().await;
                let bytes = api.image_bytes(&url_s).await.ok()?;
                tokio::task::spawn_blocking(move || {
                    let rgb = image::load_from_memory(&bytes).ok()?.to_rgb8();
                    let (w, h) = rgb.dimensions();
                    Some(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(rgb.as_raw(), w, h))
                })
                .await
                .ok()
                .flatten()
                .map(|b| (url_s, b))
            },
            |app, r| {
                let Some((url, buf)) = r else { return };
                let img = Image::from_rgb8(buf);
                if app.images.len() > 2500 {
                    app.images.clear(); // crude cap (~300 MB of thumbnails); rarely hit
                }
                app.images.insert(url.clone(), img.clone());
                for (epoch, slot, idx) in app.inflight.remove(&url).unwrap_or_default() {
                    if epoch == app.epoch {
                        app.apply_image(slot, idx, &url, img.clone());
                    }
                }
            },
        );
    }

    fn apply_image(&mut self, slot: ImgSlot, _idx: usize, url: &str, img: Image) {
        let set = |m: &VecModel<Card>, i: usize| {
            if let Some(mut c) = m.row_data(i) {
                c.img = img.clone();
                c.has_img = true;
                m.set_row_data(i, c);
            }
        };
        match slot {
            ImgSlot::Shelf(r, c) => {
                if let Some(m) = self.shelf_models.get(r)
                    && self.shelves.get(r).and_then(|s| s.items.get(c)).map(|i| i.image.as_str()) == Some(url)
                {
                    set(m, c);
                }
            }
            ImgSlot::Grid(pos) => {
                let (lo, _) = self.grid_window;
                if pos >= lo {
                    set(&self.grid_model, pos - lo);
                }
            }
            ImgSlot::Episode(pos) => {
                let (lo, _) = self.ep_window;
                if pos >= lo {
                    set(&self.ep_model, pos - lo);
                }
            }
            ImgSlot::Backdrop => self.ui.set_series_backdrop(img),
            ImgSlot::Chooser => {
                let mut c = self.ui.get_chooser_card();
                c.img = img;
                c.has_img = true;
                self.ui.set_chooser_card(c);
            }
        }
    }

    // ---------------------------------------------------------------- home
    fn load_home(&mut self) {
        let api = self.api.clone();
        spawn(async move { api.home().await }, |app, r| match r {
            Ok(shelves) => app.show_home(shelves),
            Err(e) => app.status(format!("Couldn't load home: {e:#}")),
        });
    }

    fn show_home(&mut self, shelves: Vec<ApiShelf>) {
        eprintln!(
            "[home] {} shelves: {}",
            shelves.len(),
            shelves.iter().map(|s| format!("{}({})", s.title, s.items.len())).collect::<Vec<_>>().join(", ")
        );
        self.epoch += 1;
        // keep the focused item if it still exists
        let prev_id = self
            .shelves
            .get(self.focus_row)
            .and_then(|s| s.items.get(*self.shelf_cols.get(self.focus_row).unwrap_or(&0)))
            .map(|i| i.id.clone());
        let prev_title = self.shelves.get(self.focus_row).map(|s| s.title.clone());
        self.shelves = shelves;
        self.shelf_cols = vec![0; self.shelves.len()];
        self.focus_row = 0;
        if let Some(t) = prev_title
            && let Some(r) = self.shelves.iter().position(|s| s.title == t)
        {
            self.focus_row = r;
            if let Some(id) = prev_id
                && let Some(c) = self.shelves[r].items.iter().position(|i| i.id == id)
            {
                self.shelf_cols[r] = c;
            }
        }
        self.shelf_models.clear();
        let mut rows = vec![];
        let mut y = 0.0;
        for (ri, s) in self.shelves.iter().enumerate() {
            let m =
                Rc::new(VecModel::from(s.items.iter().enumerate().map(|(i, it)| self.card(it, i)).collect::<Vec<_>>()));
            rows.push(Shelf {
                title: s.title.clone().into(),
                wide: s.wide,
                items: ModelRc::from(m.clone()),
                col: self.shelf_cols[ri] as i32,
                y,
                scroll_x: 0.0,
            });
            self.shelf_models.push(m);
            y += if s.wide { SHELF_H_WIDE } else { SHELF_H_POSTER };
        }
        self.shelves_model.set_vec(rows);
        self.page = Page::Home;
        self.stack.clear();
        self.ui.set_page("home".into());
        self.update_home_scroll();
        for (ri, s) in self.shelves.clone().iter().enumerate() {
            for (ci, it) in s.items.iter().enumerate().take(12) {
                self.want_image(&it.image, ImgSlot::Shelf(ri, ci), ci);
            }
        }
    }

    fn update_home_scroll(&mut self) {
        let r = self.focus_row;
        if let Some(mut row) = self.shelves_model.row_data(r) {
            let s = &self.shelves[r];
            let step = (if s.wide { WIDE_W } else { POSTER_W }) + GAP;
            let col = self.shelf_cols[r];
            let visible = ((SCREEN_W - 2.0 * MARGIN) / step).floor() as usize;
            let max_first = s.items.len().saturating_sub(visible);
            let first = col.saturating_sub(1).min(max_first);
            row.col = col as i32;
            row.scroll_x = first as f32 * step;
            let y = row.y;
            self.shelves_model.set_row_data(r, row);
            self.ui.set_focus_row(r as i32);
            self.ui.set_home_scroll((y - 8.0).max(0.0));
            // prefetch images around the focus
            let urls: Vec<_> =
                s.items.iter().enumerate().skip(first).take(visible + 4).map(|(i, it)| (i, it.image.clone())).collect();
            for (i, u) in urls {
                self.want_image(&u, ImgSlot::Shelf(r, i), i);
            }
        }
    }

    fn home_key(&mut self, k: &str) -> bool {
        if self.shelves.is_empty() {
            return false;
        }
        let r = self.focus_row;
        match k {
            "up" if r > 0 => self.focus_row -= 1,
            "down" if r + 1 < self.shelves.len() => self.focus_row += 1,
            "left" if self.shelf_cols[r] > 0 => self.shelf_cols[r] -= 1,
            "right" if self.shelf_cols[r] + 1 < self.shelves[r].items.len() => self.shelf_cols[r] += 1,
            "ok" => {
                let it = self.shelves[r].items[self.shelf_cols[r]].clone();
                self.open(it);
                return true;
            }
            "refresh" | "home" => {
                self.load_home();
                return true;
            }
            _ => return false,
        }
        // previous row keeps its col; just re-mark focus on old row
        if let Some(mut row) = self.shelves_model.row_data(r) {
            row.col = self.shelf_cols[r] as i32;
            self.shelves_model.set_row_data(r, row);
        }
        self.update_home_scroll();
        true
    }

    // ---------------------------------------------------------------- open/dispatch
    fn open(&mut self, it: Item) {
        match it.kind.as_str() {
            "Series" => self.open_series(it, None),
            "Season" => {
                let sid = it.series_id.clone();
                let season_id = it.id.clone();
                let api = self.api.clone();
                spawn(async move { api.get_item(&sid).await }, move |app, r| {
                    if let Ok(series) = r {
                        app.open_series(series, Some(season_id));
                    }
                });
            }
            "Episode" | "Movie" | "Video" | "MusicVideo" => self.open_chooser(it),
            _ => self.open_grid(it), // libraries, collections, folders
        }
    }

    fn push(&mut self) {
        let cur = std::mem::replace(&mut self.page, Page::Home);
        self.stack.push(cur);
    }

    fn back(&mut self) -> bool {
        if let Some(prev) = self.stack.pop() {
            self.page = prev.clone();
            match prev {
                Page::Home => {
                    self.ui.set_page("home".into());
                    self.load_home(); // progress may have changed
                }
                Page::Grid { .. } => self.render_grid(),
                Page::Series { .. } => self.render_series(),
            }
            true
        } else {
            false
        }
    }

    // ---------------------------------------------------------------- grid
    fn open_grid(&mut self, view: Item) {
        let api = self.api.clone();
        let title = view.title.clone();
        self.status("Loading…");
        spawn(async move { api.library(&view).await }, move |app, r| match r {
            Ok(items) if !items.is_empty() => {
                app.push();
                app.page = Page::Grid { title, items, focus: 0 };
                app.ui.set_status("".into());
                app.render_grid();
            }
            Ok(_) => app.status("Nothing here"),
            Err(e) => app.status(format!("Couldn't open: {e:#}")),
        });
    }

    fn render_grid(&mut self) {
        self.epoch += 1;
        let Page::Grid { title, items, focus } = &self.page else { return };
        let (title, n, focus) = (title.clone(), items.len(), *focus);
        self.ui.set_grid_title(title.into());
        self.ui.set_grid_count(n as i32);
        self.grid_window = (usize::MAX, 0);
        self.ui.set_page("grid".into());
        self.update_grid(focus);
    }

    fn update_grid(&mut self, focus: usize) {
        let Page::Grid { items, .. } = &self.page else { return };
        let items = items.clone();
        let row = focus / GRID_COLS;
        let lo = row.saturating_sub(2) * GRID_COLS;
        let hi = ((row + 4) * GRID_COLS).min(items.len());
        if (lo, hi) != self.grid_window {
            self.grid_window = (lo, hi);
            let cards: Vec<_> = (lo..hi).map(|p| self.card(&items[p], p)).collect();
            self.grid_model.set_vec(cards);
            for p in lo..hi {
                self.want_image(&items[p].image, ImgSlot::Grid(p), p);
            }
        }
        self.ui.set_grid_focus(focus as i32);
        self.ui.set_grid_scroll((row as f32 * GRID_ROW_H - 150.0).max(0.0));
    }

    fn grid_key(&mut self, k: &str) -> bool {
        let Page::Grid { items, focus, .. } = &mut self.page else { return false };
        let n = items.len();
        let f = *focus;
        let nf = match k {
            "left" if f % GRID_COLS > 0 => f - 1,
            "right" if f + 1 < n && (f + 1) % GRID_COLS != 0 => f + 1,
            "up" if f >= GRID_COLS => f - GRID_COLS,
            "down" if f + GRID_COLS < n => f + GRID_COLS,
            "down" if f / GRID_COLS < (n - 1) / GRID_COLS => n - 1,
            "pagedown" => (f + GRID_COLS * 3).min(n - 1),
            "pageup" => f.saturating_sub(GRID_COLS * 3),
            "ok" => {
                let it = items[f].clone();
                self.open(it);
                return true;
            }
            _ => return false,
        };
        *focus = nf;
        self.update_grid(nf);
        true
    }

    // ---------------------------------------------------------------- series
    fn open_series(&mut self, series: Item, want_season: Option<String>) {
        let api = self.api.clone();
        let sid = series.id.clone();
        spawn(async move { api.series(&sid).await }, move |app, r| match r {
            Ok((info, seasons)) => {
                // default season: the requested one, else the first with unwatched episodes
                let season = want_season
                    .and_then(|w| seasons.iter().position(|s| s.id == w))
                    .or_else(|| seasons.iter().position(|s| s.unplayed > 0))
                    .unwrap_or(0);
                app.push();
                app.page = Page::Series { series: info, seasons, season, eps: vec![], ep: 0, pane: 1 };
                app.render_series();
                app.load_episodes();
            }
            Err(e) => app.status(format!("Couldn't open series: {e:#}")),
        });
    }

    fn render_series(&mut self) {
        self.epoch += 1;
        let Page::Series { series, seasons, season, eps, ep, pane } = &self.page else { return };
        let (series, seasons, season, eps, ep, pane) =
            (series.clone(), seasons.clone(), *season, eps.clone(), *ep, *pane);
        self.ui.set_series_title(series.title.clone().into());
        self.ui.set_series_overview(series.overview.clone().into());
        self.ui.set_series_backdrop(Image::default());
        let bd = self.api.image_url(&series.id, "Backdrop", 1280, 720);
        self.want_image(&bd, ImgSlot::Backdrop, 0);
        self.season_model.set_vec(seasons.iter().enumerate().map(|(i, s)| self.card(s, i)).collect::<Vec<_>>());
        self.ui.set_season_focus(season as i32);
        self.ui.set_series_pane(pane as i32);
        self.ui.set_ep_count(eps.len() as i32);
        self.ep_window = (usize::MAX, 0);
        self.ui.set_page("series".into());
        self.update_eps(ep);
    }

    fn load_episodes(&mut self) {
        let Page::Series { series, seasons, season, .. } = &self.page else { return };
        let Some(s) = seasons.get(*season) else { return };
        let (api, sid, season_id) = (self.api.clone(), series.id.clone(), s.id.clone());
        let epoch = self.epoch;
        spawn(async move { api.episodes(&sid, &season_id).await }, move |app, r| {
            if app.epoch != epoch {
                return;
            }
            if let (Ok(list), Page::Series { eps, ep, .. }) = (r, &mut app.page) {
                // focus the first not-fully-watched episode
                *ep = list.iter().position(|e| !e.played).unwrap_or(0);
                *eps = list;
                let (n, f) = (eps.len(), *ep);
                app.ui.set_ep_count(n as i32);
                app.ep_window = (usize::MAX, 0);
                app.update_eps(f);
            }
        });
    }

    fn update_eps(&mut self, focus: usize) {
        let Page::Series { eps, .. } = &self.page else { return };
        let eps = eps.clone();
        let lo = focus.saturating_sub(4);
        let hi = (focus + 7).min(eps.len());
        if (lo, hi) != self.ep_window {
            self.ep_window = (lo, hi);
            let cards: Vec<_> = (lo..hi)
                .map(|p| {
                    let e = &eps[p];
                    let mut c = self.card(e, p);
                    // series page shows "E3 · Title" and the overview instead of series name
                    c.title = format!("{}. {}", e.index, e.name).into();
                    let rt = if e.runtime_min > 0 { format!("{} min · ", e.runtime_min) } else { String::new() };
                    c.subtitle = format!("{rt}{}", e.overview).into();
                    c
                })
                .collect();
            self.ep_model.set_vec(cards);
            for p in lo..hi {
                self.want_image(&eps[p].image, ImgSlot::Episode(p), p);
            }
        }
        self.ui.set_ep_focus(focus as i32);
        self.ui.set_ep_scroll((focus as f32 * EP_ROW_H - 160.0).max(0.0));
    }

    fn series_key(&mut self, k: &str) -> bool {
        let Page::Series { seasons, season, eps, ep, pane, .. } = &mut self.page else { return false };
        match (*pane, k) {
            (0, "up") if *season > 0 => {
                *season -= 1;
                self.season_changed();
            }
            (0, "down") if *season + 1 < seasons.len() => {
                *season += 1;
                self.season_changed();
            }
            (0, "right" | "ok") if !eps.is_empty() => {
                *pane = 1;
                self.ui.set_series_pane(1);
                let f = *ep;
                self.update_eps(f);
            }
            (1, "left") => {
                *pane = 0;
                self.ui.set_series_pane(0);
                self.ui.set_ep_focus(-1);
            }
            (1, "up") if *ep > 0 => {
                *ep -= 1;
                let f = *ep;
                self.update_eps(f);
            }
            (1, "down") if *ep + 1 < eps.len() => {
                *ep += 1;
                let f = *ep;
                self.update_eps(f);
            }
            (1, "pagedown") => {
                *ep = (*ep + 5).min(eps.len().saturating_sub(1));
                let f = *ep;
                self.update_eps(f);
            }
            (1, "pageup") => {
                *ep = ep.saturating_sub(5);
                let f = *ep;
                self.update_eps(f);
            }
            (1, "ok") => {
                if let Some(e) = eps.get(*ep).cloned() {
                    if e.progress > 0.01 && e.progress < 0.95 {
                        self.open_chooser(e);
                    } else {
                        self.play(e, false);
                    }
                }
            }
            _ => return false,
        }
        true
    }

    fn season_changed(&mut self) {
        let Page::Series { season, eps, ep, .. } = &mut self.page else { return };
        let s = *season;
        eps.clear();
        *ep = 0;
        self.ui.set_season_focus(s as i32);
        self.ep_model.set_vec(vec![]);
        self.ep_window = (usize::MAX, 0);
        self.ui.set_ep_count(0);
        self.epoch += 1;
        self.load_episodes();
    }

    // ---------------------------------------------------------------- chooser
    fn open_chooser(&mut self, it: Item) {
        let mut options = vec![];
        if it.progress > 0.01 && it.progress < 0.95 && it.runtime_min > 0 {
            let at = it.progress as f64 * it.runtime_min as f64 * 60.0;
            options.push((format!("Resume {}", fmt_time(at)), ChooserAction::Play { resume: true }));
            options.push(("Start over".into(), ChooserAction::Play { resume: false }));
        } else {
            options.push(("Play".into(), ChooserAction::Play { resume: false }));
        }
        if it.kind == "Episode" && !matches!(self.page, Page::Series { .. }) && !it.series_id.is_empty() {
            options.push(("Go to series".into(), ChooserAction::OpenSeries(it.series_id.clone())));
        }
        options.push(("Back".into(), ChooserAction::Close));
        let card = self.card(&it, 0);
        self.ui.set_chooser_card(card);
        self.ui.set_chooser_overview(it.overview.clone().into());
        self.ui.set_chooser_options(ModelRc::from(Rc::new(VecModel::from(
            options.iter().map(|(t, _)| SharedString::from(t.as_str())).collect::<Vec<_>>(),
        ))));
        self.ui.set_chooser_focus(0);
        self.ui.set_chooser_open(true);
        self.want_image(&it.image, ImgSlot::Chooser, 0);
        self.chooser = Some(Chooser { item: it, options, focus: 0 });
    }

    fn chooser_key(&mut self, k: &str) -> bool {
        let Some(ch) = self.chooser.as_mut() else { return false };
        match k {
            "left" if ch.focus > 0 => ch.focus -= 1,
            "right" if ch.focus + 1 < ch.options.len() => ch.focus += 1,
            "back" => {
                self.close_chooser();
                return true;
            }
            "ok" => {
                let action = ch.options[ch.focus].1.clone();
                let item = ch.item.clone();
                self.close_chooser();
                match action {
                    ChooserAction::Play { resume } => self.play(item, resume),
                    ChooserAction::OpenSeries(id) => {
                        let api = self.api.clone();
                        spawn(async move { api.get_item(&id).await }, |app, r| {
                            if let Ok(s) = r {
                                app.open_series(s, None);
                            }
                        });
                    }
                    ChooserAction::Close => {}
                }
                return true;
            }
            _ => return true, // swallow other keys while the dialog is open
        }
        self.ui.set_chooser_focus(ch.focus as i32);
        true
    }

    fn close_chooser(&mut self) {
        self.chooser = None;
        self.ui.set_chooser_open(false);
    }

    // ---------------------------------------------------------------- playback
    fn play(&mut self, it: Item, resume: bool) {
        if self.playing {
            return;
        }
        self.playing = true;
        // Hide our window while mpv plays: under sway our surface was composited over mpv's
        // dmabuf video (video invisible). The event loop keeps running (run_event_loop_until_quit).
        let _ = self.ui.hide();
        self.status(format!("Starting {}…", it.title));
        let api = self.api.clone();
        let id = it.id.clone();
        spawn(
            async move {
                let p = api.playback(&id).await?;
                let start = if resume { p.resume_sec } else { 0.0 };
                let out = player::play(api.clone(), p, start).await?;
                let next = if out.ended { api.next_episode(&id).await.ok().flatten() } else { None };
                Ok::<_, anyhow::Error>((out, next))
            },
            |app, r| {
                app.playing = false;
                let _ = app.ui.show();
                if app.fullscreen {
                    app.ui.window().set_fullscreen(true);
                }
                match r {
                    Ok((_out, next)) => {
                        app.refresh_current();
                        if let Some(n) = next {
                            app.open_chooser(n); // "Play" next episode is focused
                        }
                    }
                    Err(e) => app.status(format!("Playback failed: {e:#}")),
                }
            },
        );
    }

    /// After playback: reload progress for whatever page we're on.
    fn refresh_current(&mut self) {
        match &self.page {
            Page::Home => self.load_home(),
            Page::Series { .. } => {
                let Page::Series { ep, .. } = &self.page else { return };
                let keep = *ep;
                let Page::Series { series, seasons, season, .. } = &self.page else { return };
                let (api, sid, season_id) = (
                    self.api.clone(),
                    series.id.clone(),
                    seasons.get(*season).map(|s| s.id.clone()).unwrap_or_default(),
                );
                let epoch = self.epoch;
                spawn(async move { api.episodes(&sid, &season_id).await }, move |app, r| {
                    if app.epoch != epoch {
                        return;
                    }
                    if let (Ok(list), Page::Series { eps, ep, .. }) = (r, &mut app.page) {
                        *ep = keep.min(list.len().saturating_sub(1));
                        *eps = list;
                        let f = *ep;
                        app.ep_window = (usize::MAX, 0);
                        app.update_eps(f);
                    }
                });
            }
            Page::Grid { .. } => {}
        }
    }

    // ---------------------------------------------------------------- keys
    fn key(&mut self, k: &str) -> bool {
        if self.playing {
            return true;
        }
        if self.chooser.is_some() {
            return self.chooser_key(k);
        }
        if k == "back" {
            return self.back();
        }
        if k == "home" && !matches!(self.page, Page::Home) {
            self.stack.clear();
            self.page = Page::Home;
            self.ui.set_page("home".into());
            self.load_home();
            return true;
        }
        match self.page {
            Page::Home => self.home_key(k),
            Page::Grid { .. } => self.grid_key(k),
            Page::Series { .. } => self.series_key(k),
        }
    }
}

// ---------------------------------------------------------------- login flow
fn start(ui_weak: slint::Weak<AppWindow>) {
    let api = with_app_get(|a| a.api.clone());
    if api.cfg.server.is_empty() {
        with_app(|a| a.ui.set_loading_text("Looking for Jellyfin servers on your network…".into()));
        spawn(api::discover(Duration::from_secs(2)), move |app, found| match found.first() {
            Some(f) => {
                eprintln!("[discover] {} at {}", f.name, f.address);
                app.api.cfg.server = f.address.clone();
                let _ = app.api.cfg.save();
                // `app` is borrowed here; start() borrows it again, so run it on the next tick.
                slint::Timer::single_shot(Duration::ZERO, move || start(ui_weak));
            }
            None => {
                app.ui.set_loading_text(
                    "No Jellyfin server found on this network.\nStart Couchfin with --server http://your-server:8096"
                        .into(),
                );
                let w = ui_weak.clone();
                slint::Timer::single_shot(Duration::from_secs(10), move || start(w));
            }
        });
        return;
    }
    spawn(async move { api.logged_in().await }, move |app, r| match r {
        Ok(true) => {
            app.ui.set_user(app.api.cfg.user_name.clone().into());
            app.load_home();
        }
        Ok(false) => quick_connect(app),
        Err(e) => {
            app.status(format!("Server unreachable: {e:#} — retrying"));
            let w = ui_weak.clone();
            slint::Timer::single_shot(Duration::from_secs(5), move || start(w));
        }
    });
}

fn quick_connect(app: &mut App) {
    app.ui.set_page("login".into());
    app.ui.set_server(app.api.cfg.server.clone().into());
    let mut api = app.api.clone();
    spawn(
        async move {
            let (code, secret) = api.quick_connect_start().await?;
            eprintln!("[login] quick connect code {code}");
            let code2 = code.clone();
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.ui.set_login_code(code2.into())));
            for _ in 0..600 {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if api.quick_connect_poll(&secret).await? {
                    return Ok(api.cfg);
                }
            }
            anyhow::bail!("code expired")
        },
        |app, r: anyhow::Result<api::Config>| match r {
            Ok(cfg) => {
                app.api.cfg = cfg;
                app.ui.set_user(app.api.cfg.user_name.clone().into());
                app.load_home();
            }
            Err(e) => {
                app.status(format!("Login: {e:#}"));
                quick_connect(app);
            }
        },
    );
}

fn with_app_get<T>(f: impl FnOnce(&App) -> T) -> T {
    APP.with(|a| f(a.borrow().as_ref().expect("app")))
}

const HELP: &str = "\
Couchfin — a Jellyfin client for the TV, driven by a remote.

USAGE:
    couchfin [OPTIONS]

OPTIONS:
    --server URL     Jellyfin server, e.g. http://192.168.1.10:8096 (remembered).
                     Without it, Couchfin looks for a server on the local network.
    --user NAME      Sign in with a username and password instead of Quick Connect.
                     The password is read from $COUCHFIN_PASSWORD, or asked for.
    --fullscreen     Start fullscreen (what you want on a TV).
    --logout         Forget the saved sign-in.
    -h, --help       Show this help.
    -V, --version    Show the version.

Settings live in ~/.config/couchfin/config.json.
";

fn arg_value(args: &[String], name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    args.get(i + 1).cloned()
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{HELP}");
        return Ok(());
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("couchfin {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let known = ["--server", "--user", "--fullscreen", "--logout"];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if !known.contains(&a.as_str()) {
            anyhow::bail!("unknown option {a:?} (see --help)");
        }
        if a == "--server" || a == "--user" {
            it.next();
        }
    }

    let mut cfg = api::Config::load();
    if let Some(server) = arg_value(&args, "--server") {
        cfg.server = server.trim_end_matches('/').to_string();
        cfg.save()?;
    }
    if args.iter().any(|a| a == "--logout") {
        cfg.token.clear();
        cfg.user_id.clear();
        cfg.user_name.clear();
        cfg.save()?;
    }
    let fullscreen = args.iter().any(|a| a == "--fullscreen");

    RT.set(tokio::runtime::Builder::new_multi_thread().worker_threads(3).enable_all().build()?).ok();
    IMG_SEM.set(Arc::new(Semaphore::new(6))).ok();

    if let Some(user) = arg_value(&args, "--user") {
        if cfg.server.is_empty() {
            anyhow::bail!("--user needs a server: add --server http://your-server:8096");
        }
        let password = match std::env::var("COUCHFIN_PASSWORD") {
            Ok(p) => p,
            Err(_) => {
                eprint!("Password for {user}: ");
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                line.trim_end_matches(['\r', '\n']).to_string()
            }
        };
        let mut api = Jellyfin::new(cfg.clone());
        RT.get().unwrap().block_on(api.login_password(&user, &password))?;
        eprintln!("Signed in as {}", api.cfg.user_name);
        cfg = api.cfg;
    }

    let ui = AppWindow::new()?;
    if fullscreen {
        ui.window().set_fullscreen(true);
    }
    let shelves_model = Rc::new(VecModel::<Shelf>::default());
    let grid_model = Rc::new(VecModel::<Card>::default());
    let ep_model = Rc::new(VecModel::<Card>::default());
    let season_model = Rc::new(VecModel::<Card>::default());
    ui.set_shelves(ModelRc::from(shelves_model.clone()));
    ui.set_grid_items(ModelRc::from(grid_model.clone()));
    ui.set_episodes(ModelRc::from(ep_model.clone()));
    ui.set_seasons(ModelRc::from(season_model.clone()));
    ui.on_key(|k| {
        let mut handled = false;
        with_app(|a| handled = a.key(k.as_str()));
        handled
    });

    let weak = ui.as_weak();
    let app = App {
        ui: ui.clone_strong(),
        api: Jellyfin::new(cfg),
        epoch: 0,
        stack: vec![],
        page: Page::Home,
        shelves: vec![],
        shelf_cols: vec![],
        focus_row: 0,
        shelf_models: vec![],
        shelves_model,
        grid_model,
        grid_window: (usize::MAX, 0),
        ep_model,
        ep_window: (usize::MAX, 0),
        season_model,
        images: HashMap::new(),
        inflight: HashMap::new(),
        chooser: None,
        playing: false,
        fullscreen,
        status_timer: slint::Timer::default(),
    };
    APP.with(|a| *a.borrow_mut() = Some(app));

    // clock
    let clock = slint::Timer::default();
    let w2 = weak.clone();
    let tick = move || {
        if let Some(ui) = w2.upgrade() {
            ui.set_clock(chrono::Local::now().format("%H:%M").to_string().into());
        }
    };
    tick();
    clock.start(slint::TimerMode::Repeated, Duration::from_secs(15), tick);

    start(weak);
    ui.window().on_close_requested(|| {
        let _ = slint::quit_event_loop();
        slint::CloseRequestResponse::HideWindow
    });
    ui.show()?;
    slint::run_event_loop_until_quit()?;
    Ok(())
}
