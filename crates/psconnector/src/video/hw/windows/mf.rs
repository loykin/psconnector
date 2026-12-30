//! Media Foundation's functions, looked up when they are first needed: Windows N comes without them, and a
//! program linked to a missing library does not start at all.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{GUID, HRESULT, Interface, PCSTR, Result, s, w};

/// A function as it is looked up, before it gets its own signature
type Found = unsafe extern "system" fn() -> isize;
type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Create = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type CreateBuffer = unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT;
type CreateManager = unsafe extern "system" fn(*mut u32, *mut *mut c_void) -> HRESULT;
type Enumerate = unsafe extern "system" fn(
    GUID,
    u32,
    *const MFT_REGISTER_TYPE_INFO,
    *const MFT_REGISTER_TYPE_INFO,
    *mut *mut Option<IMFActivate>,
    *mut u32,
) -> HRESULT;

pub(super) struct Mf {
    create_sample: Create,
    create_media_type: Create,
    create_buffer: CreateBuffer,
    create_manager: CreateManager,
    enumerate: Enumerate,
}

impl Mf {
    /// Media Foundation, started for the rest of the run. None where Windows does not have it.
    pub(super) fn get() -> Option<&'static Self> {
        static MF: OnceLock<Option<Mf>> = OnceLock::new();
        MF.get_or_init(|| Self::load().inspect_err(|e| log::warn!("Media Foundation is not available: {e}")).ok())
            .as_ref()
    }

    fn load() -> Result<Self> {
        // SAFETY: each name is looked up in the library that documents it, with the signature it documents;
        // the library is never unloaded
        unsafe {
            let library = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            let find = |name: PCSTR| GetProcAddress(library, name).ok_or_else(windows::core::Error::from_thread);
            let startup = std::mem::transmute::<Found, Startup>(find(s!("MFStartup"))?);
            let mf = Self {
                create_sample: std::mem::transmute::<Found, Create>(find(s!("MFCreateSample"))?),
                create_media_type: std::mem::transmute::<Found, Create>(find(s!("MFCreateMediaType"))?),
                create_buffer: std::mem::transmute::<Found, CreateBuffer>(find(s!("MFCreateMemoryBuffer"))?),
                create_manager: std::mem::transmute::<Found, CreateManager>(find(s!("MFCreateDXGIDeviceManager"))?),
                enumerate: std::mem::transmute::<Found, Enumerate>(find(s!("MFTEnumEx"))?),
            };
            startup(MF_VERSION, MFSTARTUP_LITE).ok()?;
            Ok(mf)
        }
    }

    /// A sample holding `data`, shown at `time`.
    pub(super) fn sample(&self, data: &[u8], time: i64) -> Result<IMFSample> {
        let len = data.len() as u32;
        // SAFETY: the buffer is made `len` bytes long and is written while it is locked
        unsafe {
            let buffer: IMFMediaBuffer = made(|p| (self.create_buffer)(len, p))?;
            let mut to = std::ptr::null_mut();
            buffer.Lock(&mut to, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), to, data.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(len)?;
            let sample: IMFSample = made(|p| (self.create_sample)(p))?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;
            Ok(sample)
        }
    }

    pub(super) fn media_type(&self) -> Result<IMFMediaType> {
        // SAFETY: the call makes a media type
        unsafe { made(|p| (self.create_media_type)(p)) }
    }

    /// What hands a Direct3D device to a decoder, and the token to set the device with.
    pub(super) fn device_manager(&self) -> Result<(IMFDXGIDeviceManager, u32)> {
        let mut token = 0;
        // SAFETY: the call makes a device manager
        let manager = unsafe { made(|p| (self.create_manager)(&mut token, p)) }?;
        Ok((manager, token))
    }

    /// The first of the system's decoders for `codec` (a media subtype) that works call by call.
    pub(super) fn decoder(&self, codec: GUID) -> Result<IMFTransform> {
        let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: codec };
        let flags = MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER;
        let (mut list, mut count) = (std::ptr::null_mut::<Option<IMFActivate>>(), 0);
        // SAFETY: on success the list holds `count` entries, which are taken out before it is freed
        unsafe {
            let category = MFT_CATEGORY_VIDEO_DECODER;
            (self.enumerate)(category, flags.0 as u32, &input, std::ptr::null(), &mut list, &mut count).ok()?;
            let found: Vec<IMFActivate> = (0..count as usize).filter_map(|i| list.add(i).read()).collect();
            windows::Win32::System::Com::CoTaskMemFree(Some(list as *const c_void));
            match found.first() {
                Some(first) => first.ActivateObject(),
                None => Err(MF_E_TOPO_CODEC_NOT_FOUND.into()),
            }
        }
    }
}

/// The object a creating function hands back.
///
/// # Safety
/// On success `make` must store an owned pointer to a `T`.
unsafe fn made<T: Interface>(make: impl FnOnce(*mut *mut c_void) -> HRESULT) -> Result<T> {
    let mut object = std::ptr::null_mut();
    make(&mut object).ok()?;
    // SAFETY: the caller's promise
    Ok(unsafe { T::from_raw(object) })
}
