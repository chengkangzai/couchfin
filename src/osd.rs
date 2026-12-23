//! The volume bar over other apps (YouTube, RetroArch): `couchfin --volume` when Couchfin
//! itself isn't running.
//!
//! The first press opens a small Wayland layer-shell surface (it floats over a fullscreen app
//! and never takes the keyboard) and listens on Couchfin's socket, so the next presses go to
//! it instead of opening another. Two seconds after the last press it closes. The bar is
//! Couchfin's own Slint component (`VolumeOsd`), drawn with Slint's software renderer, so it
//! looks the same as inside Couchfin.

use crate::volume::{self, Backend, Level};
use crate::{VolumeOsd, i18n, icons, output};
use slint::ComponentHandle;
use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use smithay_client_toolkit::reexports::client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_output, wl_shm, wl_surface},
};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_layer, delegate_output, delegate_registry, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixListener;
use std::rc::Rc;
use std::time::{Duration, Instant};

const SHOWN_FOR: Duration = Duration::from_secs(2);
const MARGIN: i32 = 48;

struct Platform(Rc<MinimalSoftwareWindow>);

impl slint::platform::Platform for Platform {
    fn create_window_adapter(&self) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

struct Osd {
    registry: RegistryState,
    outputs: OutputState,
    shm: Shm,
    layer: LayerSurface,
    pool: SlotPool,
    configured: bool,
    closed: bool,
}

/// Shows `lv` and takes further presses until two seconds after the last. False when there's
/// no Wayland compositor with layer-shell here (the volume has changed anyway).
pub fn run(b: &Backend, lv: Level, lang: &str) -> bool {
    match show(b, lv, lang) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("[volume] no bar: {e:#}");
            false
        }
    }
}

fn show(b: &Backend, lv: Level, lang: &str) -> anyhow::Result<()> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init(&conn)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh)?;
    let shell = LayerShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;

    // Slint draws into memory: no window of its own
    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Platform(win.clone()))).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    i18n::set_language(lang);
    i18n::select_slint(lang);
    let ui = VolumeOsd::new()?;
    ui.set_font_family(i18n::font(lang).into());
    let size = |ui: &VolumeOsd| {
        // VolumeBar's size (Theme.scale 1): taller with the output's name under the bar
        let (w, h) = (420, if ui.get_output().is_empty() { 70 } else { 96 });
        win.set_size(slint::PhysicalSize::new(w, h));
        (w, h)
    };
    set(&ui, lv);
    ui.show()?;

    let surface = compositor.create_surface(&qh);
    let layer = shell.create_layer_surface(&qh, surface, Layer::Overlay, Some("couchfin-volume"), None);
    layer.set_anchor(Anchor::TOP | Anchor::RIGHT);
    layer.set_margin(MARGIN, MARGIN, 0, 0);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    let (w, h) = size(&ui);
    layer.set_size(w, h);
    layer.commit();
    let pool = SlotPool::new((w * h * 4) as usize, &shm)?;
    let mut osd = Osd {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        shm,
        pool,
        layer,
        configured: false,
        closed: false,
    };

    // later presses come here, as they would to Couchfin
    let path = volume::sock_path();
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    listener.set_nonblocking(true)?;
    let ino = std::fs::metadata(&path).map(|m| m.ino()).ok();

    let mut until = Instant::now() + SHOWN_FOR;
    let mut drawn_size = (0, 0);
    while Instant::now() < until && !osd.closed {
        queue.roundtrip(&mut osd)?;
        while let Ok((s, _)) = listener.accept() {
            let _ = s.set_nonblocking(false);
            let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
            for line in BufReader::new(s).lines().map_while(Result::ok) {
                if let Some(k) = volume::parse_line(&line)
                    && let Some(lv) = volume::press(b, k)
                {
                    set(&ui, lv);
                    until = Instant::now() + SHOWN_FOR;
                }
            }
        }
        let (w, h) = size(&ui);
        if (w, h) != drawn_size && osd.configured {
            osd.layer.set_size(w, h);
            win.request_redraw();
        }
        if osd.configured {
            slint::platform::update_timers_and_animations();
            let mut px = vec![PremultipliedRgbaColor::default(); (w * h) as usize];
            let drew = win.draw_if_needed(|r| {
                r.render(&mut px, w as usize);
            });
            if drew || drawn_size == (0, 0) {
                osd.present(&px, w, h)?;
                drawn_size = (w, h);
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    // leave the socket alone if a starting Couchfin has taken it over
    if std::fs::metadata(&path).map(|m| m.ino()).ok() == ino {
        let _ = std::fs::remove_file(&path);
    }
    Ok(())
}

fn set(ui: &VolumeOsd, lv: Level) {
    let silent = lv.muted || lv.percent == 0;
    ui.set_level(if silent { 0 } else { i32::from(lv.percent.min(100)) });
    ui.set_text(if silent { i18n::tr("Muted").to_string() } else { format!("{}%", lv.percent) }.into());
    ui.set_bar_icon(if silent { icons::MUTED } else { icons::SOUND }.into());
    let out = output::read(&output::dir()).and_then(|o| o.label(&o.current).map(str::to_string)).unwrap_or_default();
    ui.set_output(out.into());
}

impl Osd {
    /// Copies Slint's pixels (premultiplied RGBA) into a Wayland buffer (ARGB8888, which is
    /// premultiplied BGRA in memory) and shows it.
    fn present(&mut self, px: &[PremultipliedRgbaColor], w: u32, h: u32) -> anyhow::Result<()> {
        let (buffer, canvas) = self.pool.create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888)?;
        for (c, p) in canvas.chunks_exact_mut(4).zip(px) {
            c.copy_from_slice(&[p.blue, p.green, p.red, p.alpha]);
        }
        let s = self.layer.wl_surface();
        s.damage_buffer(0, 0, w as i32, h as i32);
        buffer.attach_to(s)?;
        self.layer.commit();
        Ok(())
    }
}

impl CompositorHandler for Osd {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for Osd {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for Osd {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.closed = true;
    }
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface, _: LayerSurfaceConfigure, _: u32) {
        self.configured = true;
    }
}

impl ShmHandler for Osd {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Osd {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState];
}

delegate_compositor!(Osd);
delegate_output!(Osd);
delegate_shm!(Osd);
delegate_layer!(Osd);
delegate_registry!(Osd);
