//! Optional voice-activity hint provided by the ReSpeaker XVF3800 USB control API.
//!
//! The XMOS firmware exposes four speech-energy values. The last one belongs to
//! its auto-selected beam, which is also the beam intended for ASR. This module
//! samples that read-only value off the audio callback thread. The local VAD
//! always remains available as a fallback when the device is unavailable.

use crate::config::RespeakerVadConfig;
use std::ffi::c_int;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use thiserror::Error;

const RESPEAKER_VENDOR_ID: u16 = 0x2886;
const RESPEAKER_PRODUCT_ID: u16 = 0x001a;
const REQUEST_TYPE_VENDOR_DEVICE_IN: u8 = 0xc0;
const REQUEST_READ: u8 = 0;
const AEC_RESOURCE_ID: u16 = 33;
const AEC_SPENERGY_COMMAND_ID: u16 = 80;
const CONTROL_SUCCESS: u8 = 0;
const CONTROL_RETRY: u8 = 64;
const RESPONSE_LENGTH: usize = 17;
const AUTO_SELECTED_BEAM_OFFSET: usize = 13;
const MAX_CONTROL_RETRIES: usize = 5;
const CONTROL_TIMEOUT_MS: u32 = 100;

/// A low-frequency, read-only monitor for the XVF3800 speech-energy signal.
pub(crate) struct RespeakerVadMonitor {
    auto_selected_energy_bits: Arc<AtomicU32>,
    has_recent_reading: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    minimum_energy: f32,
}

impl RespeakerVadMonitor {
    /// Starts a worker that polls the ReSpeaker independently of audio capture.
    pub(crate) fn start(config: &RespeakerVadConfig) -> Self {
        let auto_selected_energy_bits = Arc::new(AtomicU32::new(0.0_f32.to_bits()));
        let has_recent_reading = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));

        let worker_energy = Arc::clone(&auto_selected_energy_bits);
        let worker_healthy = Arc::clone(&has_recent_reading);
        let worker_stop = Arc::clone(&stop);
        let interval = Duration::from_millis(u64::from(config.poll_interval_ms));
        let minimum_energy = config.minimum_energy;

        let worker = thread::Builder::new()
            .name("respeaker-vad".to_owned())
            .spawn(move || {
                let context = match UsbContext::new() {
                    Ok(context) => context,
                    Err(error) => {
                        tracing::warn!(%error, "ReSpeaker VAD unavailable; using local VAD only");
                        return;
                    }
                };
                tracing::info!(
                    "ReSpeaker VAD USB monitor connected; polling speech energy every {} ms",
                    interval.as_millis()
                );

                let mut failure_reported = false;
                let mut first_reading = true;
                let mut previous_speech_state = None;
                while !worker_stop.load(Ordering::Relaxed) {
                    match context.read_auto_selected_speech_energy() {
                        Ok(energy) => {
                            worker_energy.store(energy.to_bits(), Ordering::Relaxed);
                            worker_healthy.store(true, Ordering::Relaxed);
                            if first_reading {
                                tracing::info!(
                                    energy,
                                    "ReSpeaker VAD USB monitor received first speech-energy reading"
                                );
                                first_reading = false;
                            }
                            let speech_state = energy > minimum_energy;
                            if previous_speech_state != Some(speech_state) {
                                tracing::info!(
                                    energy,
                                    speech = speech_state,
                                    "ReSpeaker VAD state changed"
                                );
                                previous_speech_state = Some(speech_state);
                            }
                            failure_reported = false;
                        }
                        Err(error) => {
                            // Avoid log floods if the microphone is unplugged or a udev rule
                            // has not yet granted the service access to the control interface.
                            if !failure_reported {
                                tracing::warn!(%error, "ReSpeaker VAD read failed; using local VAD only");
                                failure_reported = true;
                            }
                            worker_healthy.store(false, Ordering::Relaxed);
                        }
                    }
                    thread::sleep(interval);
                }
            })
            .map_err(|error| {
                tracing::warn!(%error, "Could not start ReSpeaker VAD worker; using local VAD only");
                error
            })
            .ok();

        Self {
            auto_selected_energy_bits,
            has_recent_reading,
            stop,
            worker,
            minimum_energy,
        }
    }

    /// Returns `true` for speech, or for an unavailable monitor so the local VAD
    /// remains a safe, fully functional fallback.
    pub(crate) fn indicates_speech_or_unavailable(&self) -> bool {
        if !self.has_recent_reading.load(Ordering::Relaxed) {
            return true;
        }

        f32::from_bits(self.auto_selected_energy_bits.load(Ordering::Relaxed)) > self.minimum_energy
    }
}

impl Drop for RespeakerVadMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            if let Err(error) = worker.join() {
                tracing::warn!(?error, "ReSpeaker VAD worker panicked during shutdown");
            }
        }
    }
}

#[derive(Debug, Error)]
enum RespeakerVadError {
    #[error("libusb initialization failed ({0})")]
    Initialize(c_int),
    #[error("libusb device enumeration failed ({0})")]
    Enumerate(isize),
    #[error("ReSpeaker XVF3800 USB control device was not found")]
    DeviceNotFound,
    #[error("could not open ReSpeaker XVF3800 USB control device ({0})")]
    Open(c_int),
    #[error("speech-energy USB transfer failed ({0})")]
    Transfer(c_int),
    #[error("speech-energy USB transfer returned {actual} bytes; expected {expected}")]
    ResponseLength { actual: c_int, expected: usize },
    #[error("speech-energy USB command returned status {0}")]
    DeviceStatus(u8),
    #[error("speech-energy response contains a non-finite value")]
    InvalidEnergy,
}

/// Minimal subset of libusb needed for a vendor control read.
///
/// Keeping this binding local avoids a new vendored C build on the Raspberry Pi.
/// The system's libusb runtime is already used by Seeed's official host utility.
mod ffi {
    use std::ffi::c_int;

    #[repr(C)]
    pub(super) struct Context {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub(super) struct Device {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub(super) struct DeviceHandle {
        _private: [u8; 0],
    }

    #[allow(dead_code)]
    #[repr(C)]
    pub(super) struct DeviceDescriptor {
        pub(super) b_length: u8,
        pub(super) b_descriptor_type: u8,
        pub(super) bcd_usb: u16,
        pub(super) b_device_class: u8,
        pub(super) b_device_sub_class: u8,
        pub(super) b_device_protocol: u8,
        pub(super) b_max_packet_size_0: u8,
        pub(super) id_vendor: u16,
        pub(super) id_product: u16,
        pub(super) bcd_device: u16,
        pub(super) i_manufacturer: u8,
        pub(super) i_product: u8,
        pub(super) i_serial_number: u8,
        pub(super) b_num_configurations: u8,
    }

    #[link(name = "usb-1.0")]
    unsafe extern "C" {
        pub(super) fn libusb_init(context: *mut *mut Context) -> c_int;
        pub(super) fn libusb_exit(context: *mut Context);
        pub(super) fn libusb_get_device_list(
            context: *mut Context,
            list: *mut *const *mut Device,
        ) -> isize;
        pub(super) fn libusb_free_device_list(list: *const *mut Device, unref_devices: c_int);
        pub(super) fn libusb_get_device_descriptor(
            device: *mut Device,
            descriptor: *mut DeviceDescriptor,
        ) -> c_int;
        pub(super) fn libusb_open(device: *mut Device, handle: *mut *mut DeviceHandle) -> c_int;
        pub(super) fn libusb_close(handle: *mut DeviceHandle);
        pub(super) fn libusb_control_transfer(
            handle: *mut DeviceHandle,
            request_type: u8,
            request: u8,
            value: u16,
            index: u16,
            data: *mut u8,
            length: u16,
            timeout: u32,
        ) -> c_int;
    }
}

struct UsbContext(*mut ffi::Context);

impl UsbContext {
    fn new() -> Result<Self, RespeakerVadError> {
        let mut context = std::ptr::null_mut();
        // SAFETY: `context` points to valid writable storage for libusb to fill.
        let result = unsafe { ffi::libusb_init(&mut context) };
        if result != 0 {
            return Err(RespeakerVadError::Initialize(result));
        }
        Ok(Self(context))
    }

    fn read_auto_selected_speech_energy(&self) -> Result<f32, RespeakerVadError> {
        let mut device_list = std::ptr::null();
        // SAFETY: `self.0` was initialized by libusb and `device_list` is valid
        // writable storage for the returned, null-terminated device array.
        let count = unsafe { ffi::libusb_get_device_list(self.0, &mut device_list) };
        if count < 0 {
            return Err(RespeakerVadError::Enumerate(count));
        }

        let result = (0..count).find_map(|index| {
            // SAFETY: libusb documents the returned list as containing `count`
            // entries, so this index is in bounds for the lifetime of the list.
            let device = unsafe { *device_list.offset(index) };
            let mut descriptor = std::mem::MaybeUninit::<ffi::DeviceDescriptor>::uninit();
            // SAFETY: `device` is supplied by libusb and `descriptor` is writable.
            let descriptor_result =
                unsafe { ffi::libusb_get_device_descriptor(device, descriptor.as_mut_ptr()) };
            if descriptor_result != 0 {
                return None;
            }
            // SAFETY: a zero result means libusb initialized every descriptor field.
            let descriptor = unsafe { descriptor.assume_init() };
            if descriptor.id_vendor != RESPEAKER_VENDOR_ID
                || descriptor.id_product != RESPEAKER_PRODUCT_ID
            {
                return None;
            }
            Some(Self::read_from_device(device))
        });

        // SAFETY: `device_list` is owned by this call and is no longer used after
        // this point. Passing `1` releases every reference acquired by listing,
        // preventing a persistent device-reference leak while polling.
        unsafe { ffi::libusb_free_device_list(device_list, 1) };

        result.unwrap_or(Err(RespeakerVadError::DeviceNotFound))
    }

    fn read_from_device(device: *mut ffi::Device) -> Result<f32, RespeakerVadError> {
        let mut raw_handle = std::ptr::null_mut();
        // SAFETY: `device` comes from a live libusb device list and `raw_handle`
        // is valid writable storage for the handle returned by libusb.
        let open_result = unsafe { ffi::libusb_open(device, &mut raw_handle) };
        if open_result != 0 {
            return Err(RespeakerVadError::Open(open_result));
        }
        let handle = UsbHandle(raw_handle);
        let mut response = [0_u8; RESPONSE_LENGTH];

        for _ in 0..MAX_CONTROL_RETRIES {
            // SAFETY: `handle.0` is a valid open libusb handle. `response` is a
            // writable buffer of exactly `RESPONSE_LENGTH` bytes for this request.
            let result = unsafe {
                ffi::libusb_control_transfer(
                    handle.0,
                    REQUEST_TYPE_VENDOR_DEVICE_IN,
                    REQUEST_READ,
                    0x80 | AEC_SPENERGY_COMMAND_ID,
                    AEC_RESOURCE_ID,
                    response.as_mut_ptr(),
                    RESPONSE_LENGTH as u16,
                    CONTROL_TIMEOUT_MS,
                )
            };
            if result < 0 {
                return Err(RespeakerVadError::Transfer(result));
            }
            if result != RESPONSE_LENGTH as c_int {
                return Err(RespeakerVadError::ResponseLength {
                    actual: result,
                    expected: RESPONSE_LENGTH,
                });
            }
            match response[0] {
                CONTROL_SUCCESS => {
                    let bytes: [u8; 4] =
                        response[AUTO_SELECTED_BEAM_OFFSET..]
                            .try_into()
                            .map_err(|_| RespeakerVadError::ResponseLength {
                                actual: result,
                                expected: RESPONSE_LENGTH,
                            })?;
                    let energy = f32::from_le_bytes(bytes);
                    return if energy.is_finite() && energy >= 0.0 {
                        Ok(energy)
                    } else {
                        Err(RespeakerVadError::InvalidEnergy)
                    };
                }
                CONTROL_RETRY => thread::sleep(Duration::from_millis(10)),
                status => return Err(RespeakerVadError::DeviceStatus(status)),
            }
        }

        Err(RespeakerVadError::DeviceStatus(CONTROL_RETRY))
    }
}

impl Drop for UsbContext {
    fn drop(&mut self) {
        // SAFETY: `self.0` was returned by a successful `libusb_init` call and is
        // released exactly once when the monitor worker exits.
        unsafe { ffi::libusb_exit(self.0) };
    }
}

struct UsbHandle(*mut ffi::DeviceHandle);

impl Drop for UsbHandle {
    fn drop(&mut self) {
        // SAFETY: this handle was produced by a successful `libusb_open` call and
        // is released exactly once after its synchronous control transfer ends.
        unsafe { ffi::libusb_close(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_energy_uses_the_auto_selected_beam() {
        let mut response = [0_u8; RESPONSE_LENGTH];
        response[0] = CONTROL_SUCCESS;
        response[1..5].copy_from_slice(&1.0_f32.to_le_bytes());
        response[5..9].copy_from_slice(&2.0_f32.to_le_bytes());
        response[9..13].copy_from_slice(&3.0_f32.to_le_bytes());
        response[13..17].copy_from_slice(&4.0_f32.to_le_bytes());

        let bytes = response[AUTO_SELECTED_BEAM_OFFSET..]
            .try_into()
            .expect("the fixed auto-selected-beam slice is four bytes");
        assert_eq!(f32::from_le_bytes(bytes), 4.0);
    }
}
