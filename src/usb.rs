//! USB bulk transport for Switch 2 controllers (including Charging Grip BEE-010).
use crate::joycon::*;
use nusb::{
    ErrorKind,
    descriptors::TransferType,
    transfer::{Buffer, Bulk, Direction, In, Out},
};
use std::time::Duration;
use tokio::sync::mpsc::unbounded_channel;

const NINTENDO_VID: u16 = 0x057E;
const VENDOR_INTERFACE: u8 = 1;

fn map_usb_err(e: nusb::Error) -> Fail {
    match e.kind() {
        #[cfg(target_os = "windows")]
        ErrorKind::Unsupported => Fail::Problem(
            "Windows didn't bind WinUSB to Interface 1 of this controller. Use Zadig to install WinUSB on Interface 1 (not Interface 0).",
        ),
        ErrorKind::PermissionDenied | ErrorKind::Busy => {
            #[cfg(target_os = "windows")]
            {
                Fail::Problem(
                    "USB interface is busy or blocked. Close Steam or browser controller tools and try again.",
                )
            }
            #[cfg(not(target_os = "windows"))]
            {
                Fail::Problem(
                    "USB permission denied or busy. Check udev permissions or close other apps using the controller.",
                )
            }
        }
        _ => lost(e),
    }
}

pub async fn open(kind: Kind) -> Res<Option<Wire>> {
    let devices: Vec<_> = nusb::list_devices()
        .await
        .map_err(lost)?
        .filter(|d| d.vendor_id() == NINTENDO_VID && d.product_id() == kind.pid())
        .collect();
    if devices.is_empty() {
        return Ok(None);
    }

    let mut last_err = None;
    for info in devices {
        let device = match info.open().await {
            Ok(d) => d,
            Err(e) => {
                last_err = Some(map_usb_err(e));
                continue;
            }
        };
        // Never call set_configuration on Windows WinUSB (returns Unsupported).
        let interface = match device.detach_and_claim_interface(VENDOR_INTERFACE).await {
            Ok(i) => i,
            Err(e) => {
                last_err = Some(map_usb_err(e));
                continue;
            }
        };
        let Some(desc) = interface.descriptor() else {
            last_err = Some(Fail::Problem("This controller's USB layout isn't the one the app expects."));
            continue;
        };
        let (mut out_addr, mut in_addr) = (None, None);
        for ep in desc.endpoints() {
            if ep.transfer_type() == TransferType::Bulk {
                match ep.direction() {
                    Direction::Out => out_addr.get_or_insert(ep.address()),
                    Direction::In => in_addr.get_or_insert(ep.address()),
                };
            }
        }
        let (Some(out_addr), Some(in_addr)) = (out_addr, in_addr) else {
            last_err = Some(Fail::Problem("This controller's USB layout isn't the one the app expects."));
            continue;
        };
        let (mut ep_out, mut ep_in) =
            match (interface.endpoint::<Bulk, Out>(out_addr), interface.endpoint::<Bulk, In>(in_addr)) {
                (Ok(o), Ok(i)) => (o, i),
                (Err(e), _) | (_, Err(e)) => {
                    last_err = Some(map_usb_err(e));
                    continue;
                }
            };

        let mps = ep_in.max_packet_size().max(64);
        // nusb requires IN requested_len to be a nonzero multiple of max_packet_size
        // and large enough for the 16-byte header + 64-byte flash chunk (80 bytes).
        let in_len = 256usize.div_ceil(mps) * mps;

        let ((out, mut cmds), (tell, notes)) = (unbounded_channel::<Vec<u8>>(), unbounded_channel());
        tokio::spawn(async move {
            let _keep = (device, interface);
            ep_in.submit(Buffer::new(in_len));
            loop {
                tokio::select! {
                    c = cmds.recv() => match c {
                        Some(c) => {
                            ep_out.submit(c.into());
                            match tokio::time::timeout(Duration::from_secs(2), ep_out.next_complete()).await {
                                Ok(comp) if comp.status.is_ok() => {}
                                _ => break,
                            }
                        }
                        None => break,
                    },
                    comp = ep_in.next_complete() => {
                        if comp.status.is_err() {
                            break;
                        }
                        if !comp.buffer.is_empty() && tell.send(comp.buffer[..].to_vec()).is_err() {
                            break;
                        }
                        ep_in.submit(comp.buffer);
                    }
                }
            }
        });
        return Ok(Some(Wire { out, notes, transport: Transport::Usb }));
    }

    match last_err {
        Some(e) => Err(e),
        None => Ok(None),
    }
}
