//! What both programs draw with: Direct3D 11, as GPUI does.

#![allow(unsafe_code)] // Calls into Windows, on the thread that made what they're about.

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice,
};
use windows_core::{Error, Interface as _, Result};

pub struct Drawing {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub adapter: IDXGIAdapter,
}

/// The graphics card, or Windows' own drawing without one.
pub fn drawing() -> Result<Drawing> {
    made_with(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| made_with(D3D_DRIVER_TYPE_WARP))
}

fn made_with(kind: D3D_DRIVER_TYPE) -> Result<Drawing> {
    let (mut device, mut context) = (None, None);
    // Safety: every place written to is ours.
    unsafe {
        D3D11CreateDevice(
            None,
            kind,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let (Some(device), Some(context)) = (device, context) else {
            return Err(Error::empty());
        };
        let device: ID3D11Device = device;
        let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
        Ok(Drawing {
            device,
            context,
            adapter,
        })
    }
}

/// Two pictures in turn, shown pixel for pixel.
pub fn chain(width: u32, height: u32, alpha: DXGI_ALPHA_MODE) -> DXGI_SWAP_CHAIN_DESC1 {
    DXGI_SWAP_CHAIN_DESC1 {
        Width: width,
        Height: height,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: alpha,
        ..Default::default()
    }
}
