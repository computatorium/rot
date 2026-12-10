use std::ffi::c_void;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

use khronos_egl as egl;
use libmpv2::Mpv;
use libmpv2::render::{OpenGLInitParams, RenderContext, RenderParam, RenderParamApiType};
use rot_ui::NativeSurface;
use wayland_egl::WlEglSurface;

const EGL: egl::Instance<egl::Static> = egl::Instance::new(egl::Static);

enum Cmd {
    Draw,
    Resize(u32, u32),
    Stop,
}

pub struct Video {
    tx: Sender<Cmd>,
    thread: Option<JoinHandle<()>>,
}

impl Video {
    pub fn start(
        mpv: Arc<Mpv>,
        native: NativeSurface,
        size: (u32, u32),
        failed: impl FnOnce(String) + Send + 'static,
    ) -> Result<Video, String> {
        let (tx, rx) = channel();
        let draw = tx.clone();
        let (ready_tx, ready_rx) = channel();
        let thread = std::thread::Builder::new()
            .name("mpv-render".into())
            .spawn(move || {
                let mut ready = Some(ready_tx);
                if let Err(e) = render(&mpv, native, size, &rx, draw, &mut ready) {
                    match ready {
                        Some(r) => {
                            let _ = r.send(Err(e));
                        }
                        None => failed(e),
                    }
                }
            })
            .map_err(|e| format!("cannot start the render thread: {e}"))?;
        let video = Video {
            tx,
            thread: Some(thread),
        };
        ready_rx
            .recv()
            .map_err(|_| "the render thread stopped".to_string())??;
        Ok(video)
    }

    pub fn resize(&self, size: (u32, u32)) {
        let _ = self.tx.send(Cmd::Resize(size.0, size.1));
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn gl_symbol(_: &(), name: &str) -> *mut c_void {
    EGL.get_proc_address(name)
        .map_or(std::ptr::null_mut(), |f| f as *mut c_void)
}

fn dims(size: (u32, u32)) -> (i32, i32) {
    (
        i32::try_from(size.0).unwrap_or(i32::MAX).max(1),
        i32::try_from(size.1).unwrap_or(i32::MAX).max(1),
    )
}

#[allow(unsafe_code, reason = "EGL on the compositor's wl_surface")]
fn render(
    mpv: &Mpv,
    native: NativeSurface,
    size: (u32, u32),
    rx: &Receiver<Cmd>,
    draw: Sender<Cmd>,
    ready: &mut Option<Sender<Result<(), String>>>,
) -> Result<(), String> {
    let at = |call: &'static str| move |e: egl::Error| format!("{call}: {e}");
    let (mut w, mut h) = dims(size);
    let display = unsafe { EGL.get_display(native.display) }.ok_or("eglGetDisplay failed")?;
    EGL.initialize(display).map_err(at("eglInitialize"))?;
    EGL.bind_api(egl::OPENGL_API).map_err(at("eglBindAPI"))?;
    let config = EGL
        .choose_first_config(
            display,
            &[
                egl::SURFACE_TYPE,
                egl::WINDOW_BIT,
                egl::RENDERABLE_TYPE,
                egl::OPENGL_BIT,
                egl::RED_SIZE,
                8,
                egl::GREEN_SIZE,
                8,
                egl::BLUE_SIZE,
                8,
                egl::NONE,
            ],
        )
        .map_err(at("eglChooseConfig"))?
        .ok_or("no EGL config for OpenGL")?;
    let context = EGL
        .create_context(display, config, None, &[egl::NONE])
        .map_err(at("eglCreateContext"))?;
    let window = unsafe { WlEglSurface::new_from_raw(native.surface.cast(), w, h) }
        .map_err(|e| format!("wl_egl_window_create: {e}"))?;
    let surface = unsafe { EGL.create_window_surface(display, config, window.ptr() as _, None) }
        .map_err(at("eglCreateWindowSurface"))?;
    EGL.make_current(display, Some(surface), Some(surface), Some(context))
        .map_err(at("eglMakeCurrent"))?;
    let _ = EGL.swap_interval(display, 0);

    let outcome = (|| {
        let mut rc: RenderContext<'_> = mpv
            .create_render_context(vec![
                RenderParam::ApiType(RenderParamApiType::OpenGl),
                RenderParam::InitParams(OpenGLInitParams {
                    get_proc_address: gl_symbol,
                    ctx: (),
                }),
                RenderParam::WaylandDisplay(native.display),
            ])
            .map_err(|e| format!("mpv render context: {e}"))?;
        rc.set_update_callback(move || {
            let _ = draw.send(Cmd::Draw);
        });
        if let Some(r) = ready.take() {
            let _ = r.send(Ok(()));
        }
        let mut result = Ok(());
        while let Ok(cmd) = rx.recv() {
            let mut cmd = cmd;
            loop {
                match cmd {
                    Cmd::Stop => break,
                    Cmd::Resize(nw, nh) => {
                        (w, h) = dims((nw, nh));
                        window.resize(w, h, 0, 0);
                    }
                    Cmd::Draw => {}
                }
                match rx.try_recv() {
                    Ok(next) => cmd = next,
                    Err(_) => break,
                }
            }
            if matches!(cmd, Cmd::Stop) {
                break;
            }
            if let Err(e) = rc.render::<()>(0, w, h, true) {
                result = Err(format!("mpv render: {e}"));
                break;
            }
            if let Err(e) = EGL.swap_buffers(display, surface) {
                result = Err(format!("eglSwapBuffers: {e}"));
                break;
            }
            rc.report_swap();
        }
        result
    })();

    let _ = EGL.make_current(display, None, None, None);
    let _ = EGL.destroy_surface(display, surface);
    let _ = EGL.destroy_context(display, context);
    let _ = EGL.terminate(display);
    outcome
}
