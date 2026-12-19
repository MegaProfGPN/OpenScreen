use super::NativeFrameBuffer;
use windows::core::Interface;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_WRITE,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, IDXGIFactory2,
    IDXGIFactory5, IDXGIFactory6, IDXGISwapChain1, DXGI_ADAPTER_FLAG_SOFTWARE,
    DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_GPU_PREFERENCE_MINIMUM_POWER, DXGI_MWA_NO_ALT_ENTER,
    DXGI_PRESENT, DXGI_PRESENT_ALLOW_TEARING, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

/// Selects the integrated / low-power GPU that physically drives DWM & the laptop display via
/// `IDXGIFactory6::EnumAdapterByGpuPreference(DXGI_GPU_PREFERENCE_MINIMUM_POWER)` (falling back
/// to primary desktop output adapter on single-GPU desktops). On NVIDIA Optimus / AMD hybrid
/// laptops, this keeps OpenScreen 100% on the iGPU with ZERO cross-GPU PCIe copies and ZERO
/// NVIDIA dGPU wake-ups!
unsafe fn find_primary_desktop_adapter() -> Option<IDXGIAdapter> {
    let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
    if let Ok(factory6) = factory.cast::<IDXGIFactory6>() {
        for idx in 0..8u32 {
            let Ok(adapter) = factory6.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                idx,
                DXGI_GPU_PREFERENCE_MINIMUM_POWER,
            ) else {
                break;
            };
            if let Ok(desc) = adapter.GetDesc1() {
                if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) == 0 {
                    if let Ok(base) = adapter.cast::<IDXGIAdapter>() {
                        return Some(base);
                    }
                }
            }
        }
    }

    let mut fallback: Option<IDXGIAdapter> = None;
    for adapter_idx in 0..8u32 {
        let Ok(adapter) = factory.EnumAdapters1(adapter_idx) else {
            break;
        };
        for output_idx in 0..8u32 {
            let Ok(output) = adapter.EnumOutputs(output_idx) else {
                break;
            };
            let Ok(desc) = output.GetDesc() else {
                continue;
            };
            if !desc.AttachedToDesktop.as_bool() {
                continue;
            }
            let coords = desc.DesktopCoordinates;
            if coords.right <= coords.left || coords.bottom <= coords.top {
                continue;
            }
            if coords.left == 0 && coords.top == 0 {
                return adapter.cast().ok();
            }
            if fallback.is_none() {
                fallback = adapter.cast().ok();
            }
        }
    }
    fallback
}

/// Direct3D 11 GPU Flip-Model SwapChain presenter bound to the Safe Screen HWND.
/// Runs on the primary desktop adapter (same GPU as DWM & DXGI capture), uses a 3-slot
/// ring buffer of staging textures to avoid GPU pipeline stalls, and enables
/// `DXGI_PRESENT_ALLOW_TEARING` with 3 backbuffers for silky-smooth 120 FPS delivery
/// without stalling 120/144Hz desktop composition!
pub(super) struct D3D11Presenter {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    swap_chain: IDXGISwapChain1,
    staging: [Option<ID3D11Texture2D>; 3],
    staging_idx: usize,
    buf_w: u32,
    buf_h: u32,
    allow_tearing: bool,
    pub(super) backend_label: &'static str,
}

impl D3D11Presenter {
    unsafe fn create_staging_ring(
        device: &ID3D11Device,
        w: u32,
        h: u32,
    ) -> [Option<ID3D11Texture2D>; 3] {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
        };
        let mut ring: [Option<ID3D11Texture2D>; 3] = [None, None, None];
        for slot in &mut ring {
            let mut tex: Option<ID3D11Texture2D> = None;
            if device.CreateTexture2D(&desc, None, Some(&mut tex)).is_ok() {
                *slot = tex;
            }
        }
        ring
    }

    pub(super) unsafe fn new(hwnd: HWND, init_w: u32, init_h: u32) -> Option<Self> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        let feature_levels = [D3D_FEATURE_LEVEL_11_0];

        // Prefer the exact DXGI adapter owning the primary desktop output (avoids cross-GPU
        // NVIDIA <-> AMD/Intel PCIe DWM stalls on hybrid laptops!).
        let primary_adapter = find_primary_desktop_adapter();
        let (ok, label) = if let Some(ref adapter) = primary_adapter {
            if D3D11CreateDevice(
                Some(adapter),
                D3D_DRIVER_TYPE_UNKNOWN,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .is_ok()
            {
                (true, "d3d11-flip-igpu")
            } else {
                (false, "none")
            }
        } else {
            (false, "none")
        };

        let (ok, label) = if ok {
            (true, label)
        } else if D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .is_ok()
        {
            (true, "d3d11-flip-hw")
        } else if D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_WARP,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .is_ok()
        {
            (true, "d3d11-flip-warp")
        } else {
            (false, "none")
        };

        if !ok {
            return None;
        }

        let device = device?;
        let context = context?;
        let dxgi_device: IDXGIDevice = device.cast().ok()?;
        let adapter = dxgi_device.GetAdapter().ok()?;
        let factory: IDXGIFactory2 = adapter.GetParent().ok()?;

        let allow_tearing = factory
            .cast::<IDXGIFactory5>()
            .ok()
            .map(|f5| {
                let mut supported: u32 = 0;
                f5.CheckFeatureSupport(
                    DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                    (&mut supported as *mut u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                )
                .is_ok()
                    && supported != 0
            })
            .unwrap_or(false);

        let swap_flags = if allow_tearing {
            DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32
        } else {
            0
        };

        let buf_w = init_w.max(16);
        let buf_h = init_h.max(16);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: buf_w,
            Height: buf_h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 3,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: swap_flags,
        };

        let swap_chain = factory
            .CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)
            .ok()?;
        let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
        let staging = Self::create_staging_ring(&device, buf_w, buf_h);

        Some(Self {
            device,
            context,
            swap_chain,
            staging,
            staging_idx: 0,
            buf_w,
            buf_h,
            allow_tearing,
            backend_label: label,
        })
    }

    pub(super) unsafe fn present_bgra(&mut self, frame: &NativeFrameBuffer) -> bool {
        let fw = frame.width.max(0) as u32;
        let fh = frame.height.max(0) as u32;
        let expected_len = (fw as usize)
            .checked_mul(fh as usize)
            .and_then(|n| n.checked_mul(4));
        if fw == 0 || fh == 0 || expected_len.is_none_or(|len| frame.bgra.len() < len) {
            return false;
        }

        if fw != self.buf_w || fh != self.buf_h {
            self.staging = [None, None, None];
            self.context.ClearState();
            self.context.Flush();
            let resize_flags = if self.allow_tearing {
                DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING
            } else {
                DXGI_SWAP_CHAIN_FLAG(0)
            };
            if self
                .swap_chain
                .ResizeBuffers(3, fw, fh, DXGI_FORMAT_B8G8R8A8_UNORM, resize_flags)
                .is_err()
            {
                return false;
            }
            self.buf_w = fw;
            self.buf_h = fh;
            self.staging_idx = 0;
            self.staging = Self::create_staging_ring(&self.device, fw, fh);
        }

        let idx = self.staging_idx;
        self.staging_idx = (idx + 1) % self.staging.len();
        let Some(ref staging) = self.staging[idx] else {
            return false;
        };
        let Ok(back_buffer) = self.swap_chain.GetBuffer::<ID3D11Texture2D>(0) else {
            return false;
        };

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        if self
            .context
            .Map(staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped))
            .is_err()
        {
            return false;
        }

        let src_stride = (fw as usize).saturating_mul(4);
        let dst_stride = mapped.RowPitch as usize;
        let expected_src = src_stride.saturating_mul(fh as usize);
        if mapped.pData.is_null() || dst_stride < src_stride || frame.bgra.len() < expected_src {
            self.context.Unmap(staging, 0);
            return false;
        }
        let dst_base = mapped.pData.cast::<u8>();
        if dst_stride == src_stride {
            std::ptr::copy_nonoverlapping(frame.bgra.as_ptr(), dst_base, expected_src);
        } else {
            for y in 0..(fh as usize) {
                std::ptr::copy_nonoverlapping(
                    frame.bgra.as_ptr().add(y * src_stride),
                    dst_base.add(y * dst_stride),
                    src_stride,
                );
            }
        }
        self.context.Unmap(staging, 0);

        self.context.CopyResource(&back_buffer, staging);
        let present_flags = if self.allow_tearing {
            DXGI_PRESENT_ALLOW_TEARING
        } else {
            DXGI_PRESENT(0)
        };
        self.swap_chain.Present(0, present_flags).is_ok()
    }
}
