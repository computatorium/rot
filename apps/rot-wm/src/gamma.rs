//! `wlr-gamma-control-unstable-v1`: colour temperature tools (gammastep,
//! wlsunset). One control per output at a time; its ramp goes to the CRTC
//! (DRM gamma) and is re-applied after modesets, DPMS and resume. A
//! destroyed control restores the linear ramp; a removed output fails its
//! control. The ramp is read from the client's file without ever blocking
//! the compositor (non-regular files and short files fail the control).
//! Sandboxed clients cannot bind the global.

use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;

use smithay::output::Output;
use smithay::reexports::wayland_protocols_wlr::gamma_control::v1::server::{
    zwlr_gamma_control_manager_v1::{self, ZwlrGammaControlManagerV1},
    zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
};
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New,
};
use tracing::{debug, info};

use crate::state::Rot;

const VERSION: u32 = 1;

/// Active controls, one per output.
#[derive(Default)]
pub struct Gamma {
    controls: Vec<(Output, ZwlrGammaControlV1)>,
}

impl Gamma {
    pub fn new(dh: &DisplayHandle) -> Gamma {
        dh.create_global::<Rot, ZwlrGammaControlManagerV1, ()>(VERSION, ());
        Gamma::default()
    }

    /// The output went away: its control fails.
    pub fn output_removed(&mut self, output: &Output) {
        self.controls.retain(|(o, c)| {
            if o == output {
                c.failed();
            }
            o != output
        });
    }
}

/// The identity ramp for `n` entries per channel (red, green, blue
/// concatenated).
pub fn linear_ramp(n: usize) -> Vec<u16> {
    let one: Vec<u16> = (0..n)
        .map(|i| {
            if n <= 1 {
                u16::MAX
            } else {
                ((i as u64 * u64::from(u16::MAX)) / (n as u64 - 1)) as u16
            }
        })
        .collect();
    one.repeat(3)
}

/// Decode a ramp of exactly `3 * size` native-endian u16 values.
pub fn decode_ramp(bytes: &[u8], size: usize) -> Option<Vec<u16>> {
    (bytes.len() == 6 * size).then(|| {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_ne_bytes(*b))
            .collect()
    })
}

/// Read the ramp file without blocking: only regular files (memfd, tmp
/// files) of the exact size are accepted.
fn read_ramp(fd: OwnedFd, size: usize) -> Result<Vec<u16>, String> {
    let f = std::fs::File::from(fd);
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("gamma ramp is not a regular file".into());
    }
    let mut bytes = vec![0u8; 6 * size];
    f.read_exact_at(&mut bytes, 0).map_err(|e| e.to_string())?;
    decode_ramp(&bytes, size).ok_or_else(|| "gamma ramp size mismatch".into())
}

impl GlobalDispatch<ZwlrGammaControlManagerV1, ()> for Rot {
    fn bind(
        _rot: &mut Rot,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrGammaControlManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Rot>,
    ) {
        init.init(resource, ());
    }

    fn can_view(client: Client, _data: &()) -> bool {
        crate::protocols::unrestricted(&client)
    }
}

impl Dispatch<ZwlrGammaControlManagerV1, ()> for Rot {
    fn request(
        rot: &mut Rot,
        _client: &Client,
        _manager: &ZwlrGammaControlManagerV1,
        request: zwlr_gamma_control_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Rot>,
    ) {
        let zwlr_gamma_control_manager_v1::Request::GetGammaControl { id, output } = request else {
            return;
        };
        let output = Output::from_resource(&output);
        let control = init.init(id, output.clone());
        let Some(output) = output.filter(|o| rot.c.output_id(o).is_some()) else {
            control.failed();
            return;
        };
        let size = crate::backend::gamma_size(rot, &output);
        if size == 0 || rot.c.gamma.controls.iter().any(|(o, _)| o == &output) {
            control.failed();
            return;
        }
        control.gamma_size(size);
        rot.c.gamma.controls.push((output, control));
    }
}

impl Dispatch<ZwlrGammaControlV1, Option<Output>> for Rot {
    fn request(
        rot: &mut Rot,
        _client: &Client,
        control: &ZwlrGammaControlV1,
        request: zwlr_gamma_control_v1::Request,
        _data: &Option<Output>,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Rot>,
    ) {
        let zwlr_gamma_control_v1::Request::SetGamma { fd } = request else {
            return;
        };
        let Some(output) = rot
            .c
            .gamma
            .controls
            .iter()
            .find(|(_, c)| c == control)
            .map(|(o, _)| o.clone())
        else {
            return; // already failed
        };
        let size = crate::backend::gamma_size(rot, &output) as usize;
        let res = read_ramp(fd, size)
            .and_then(|ramp| crate::backend::set_gamma(rot, &output, Some(ramp)));
        match res {
            Ok(()) => debug!(output = %output.name(), "gamma set"),
            Err(e) => {
                info!(output = %output.name(), "gamma control failed: {e}");
                rot.c.gamma.controls.retain(|(_, c)| c != control);
                let _ = crate::backend::set_gamma(rot, &output, None);
                control.failed();
            }
        }
    }

    fn destroyed(
        rot: &mut Rot,
        _client: ClientId,
        control: &ZwlrGammaControlV1,
        _data: &Option<Output>,
    ) {
        let Some(i) = rot.c.gamma.controls.iter().position(|(_, c)| c == control) else {
            return;
        };
        let (output, _) = rot.c.gamma.controls.remove(i);
        let _ = crate::backend::set_gamma(rot, &output, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_ramp_spans_the_range() {
        let r = linear_ramp(256);
        assert_eq!(r.len(), 768);
        assert_eq!((r[0], r[255]), (0, u16::MAX));
        assert_eq!(&r[..256], &r[256..512]);
        assert!(r[..256].windows(2).all(|w| w[0] < w[1]));
        assert_eq!(linear_ramp(1), vec![u16::MAX; 3]);
    }

    #[test]
    fn ramps_must_have_the_exact_size() {
        let bytes: Vec<u8> = (0..12u16).flat_map(|v| v.to_ne_bytes()).collect();
        assert_eq!(decode_ramp(&bytes, 4), Some((0..12).collect()));
        assert_eq!(decode_ramp(&bytes, 3), None);
        assert_eq!(decode_ramp(&bytes[..23], 4), None);
    }

    #[test]
    fn pipes_are_refused() {
        let (r, _w) = std::io::pipe().unwrap();
        let e = read_ramp(OwnedFd::from(r), 4).unwrap_err();
        assert!(e.contains("regular file"), "{e}");
    }
}
