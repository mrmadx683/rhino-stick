//! Resolve Windows' instance GUID for an attached X-55, without acquiring it.
use super::Controller;
use std::ffi::c_void;
use windows_sys::{
    core::GUID,
    Win32::{Devices::HumanInterfaceDevice::*, System::LibraryLoader::GetModuleHandleW},
};

// IDirectInput8W prefix in the Windows SDK dinput.h, through EnumDevices.
#[repr(C)]
struct Interface {
    vtable: *const Methods,
}
#[repr(C)]
struct Methods {
    query_interface: *const c_void,
    add_ref: *const c_void,
    release: unsafe extern "system" fn(*mut Interface) -> u32,
    create_device: *const c_void,
    enumerate: unsafe extern "system" fn(
        *mut Interface,
        u32,
        LPDIENUMDEVICESCALLBACKW,
        *mut c_void,
        u32,
    ) -> i32,
}

struct Match {
    product: u32,
    found: Option<[u8; 16]>,
    duplicate: bool,
}

unsafe extern "system" fn visit(info: *mut DIDEVICEINSTANCEW, context: *mut c_void) -> i32 {
    // SAFETY: EnumDevices calls synchronously with a DIDEVICEINSTANCEW
    // and the exact Match pointer supplied below.
    let (info, search) = unsafe { (&*info, &mut *context.cast::<Match>()) };
    if info.guidProduct.data1 == search.product {
        let g = info.guidInstance;
        let mut bytes = [0u8; 16];
        bytes[0..4].copy_from_slice(&g.data1.to_le_bytes());
        bytes[4..6].copy_from_slice(&g.data2.to_le_bytes());
        bytes[6..8].copy_from_slice(&g.data3.to_le_bytes());
        bytes[8..].copy_from_slice(&g.data4);
        search.duplicate = search.found.replace(bytes).is_some();
    }
    DIENUM_CONTINUE as i32
}

pub(super) fn active(controller: Controller) -> Result<[u8; 16], String> {
    let iid = GUID::from_u128(0xbf798031_483a_4da2_aa99_5d64ed369700);
    let mut instance = std::ptr::null_mut();
    let mut search = Match {
        product: (u32::from(controller.pid()) << 16) | u32::from(rhino_input::VID_SAIKTEK),
        found: None,
        duplicate: false,
    };
    // SAFETY: request the Unicode DirectInput 8 interface and use its SDK
    // vtable only until Release. The context outlives all callbacks.
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        if DirectInput8Create(
            module,
            DIRECTINPUT_VERSION,
            &iid,
            &mut instance,
            std::ptr::null_mut(),
        ) < 0
            || instance.is_null()
        {
            return Err("Windows DirectInput is unavailable.".into());
        }
        let ptr = instance.cast::<Interface>();
        let methods = &*(*ptr).vtable;
        let hr = (methods.enumerate)(
            ptr,
            DI8DEVCLASS_GAMECTRL,
            Some(visit),
            std::ptr::from_mut(&mut search).cast(),
            DIEDFL_ATTACHEDONLY,
        );
        (methods.release)(ptr);
        if hr < 0 {
            return Err(format!("Could not list Windows controllers ({hr:#x})."));
        }
    }
    if search.duplicate {
        return Err("Connect only one X-55 of this type to manage calibration.".into());
    }
    search.found.ok_or_else(|| {
        format!(
            "Connect the X-55 {} to check Windows calibration.",
            controller.label()
        )
    })
}
