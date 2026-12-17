/// crisp hardware bilinear filtering.
#[cfg(windows)]
pub(super) struct GpuVideoDownscaler {
    video_device: windows::Win32::Graphics::Direct3D11::ID3D11VideoDevice,
    video_context: windows::Win32::Graphics::Direct3D11::ID3D11VideoContext,
    enumerator: windows::Win32::Graphics::Direct3D11::ID3D11VideoProcessorEnumerator,
    processor: windows::Win32::Graphics::Direct3D11::ID3D11VideoProcessor,
    output_tex: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    output_view: windows::Win32::Graphics::Direct3D11::ID3D11VideoProcessorOutputView,
    pub(super) in_w: u32,
    pub(super) in_h: u32,
    pub(super) out_w: u32,
    pub(super) out_h: u32,
    pub(super) format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
}

#[cfg(windows)]
impl GpuVideoDownscaler {
    pub(super) unsafe fn try_new(
        device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
        context: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    ) -> Option<Self> {
        use windows::core::Interface;
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Direct3D11::{
            ID3D11Resource, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDevice,
            ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET, D3D11_TEX2D_VPOV,
            D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
            D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            D3D11_VPOV_DIMENSION_TEXTURE2D,
        };
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_RATIONAL, DXGI_SAMPLE_DESC};

        let video_device: ID3D11VideoDevice = device.cast().ok()?;
        let video_context: ID3D11VideoContext = context.cast().ok()?;

        let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: 120,
                Denominator: 1,
            },
            InputWidth: in_w,
            InputHeight: in_h,
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: 120,
                Denominator: 1,
            },
            OutputWidth: out_w,
            OutputHeight: out_h,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let enumerator = video_device
            .CreateVideoProcessorEnumerator(&content_desc)
            .ok()?;
        let processor = video_device.CreateVideoProcessor(&enumerator, 0).ok()?;

        let tex_desc = D3D11_TEXTURE2D_DESC {
            Width: out_w,
            Height: out_h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut out_tex: Option<ID3D11Texture2D> = None;
        device
            .CreateTexture2D(&tex_desc, None, Some(&mut out_tex))
            .ok()?;
        let output_tex = out_tex?;

        let out_res: ID3D11Resource = output_tex.cast().ok()?;
        let out_view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut out_view: Option<ID3D11VideoProcessorOutputView> = None;
        video_device
            .CreateVideoProcessorOutputView(
                &out_res,
                &enumerator,
                &out_view_desc,
                Some(&mut out_view),
            )
            .ok()?;
        let output_view = out_view?;

        let src_rc = RECT {
            left: 0,
            top: 0,
            right: in_w as i32,
            bottom: in_h as i32,
        };
        let dst_rc = RECT {
            left: 0,
            top: 0,
            right: out_w as i32,
            bottom: out_h as i32,
        };
        video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&src_rc));
        video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dst_rc));
        video_context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&dst_rc));

        Some(Self {
            video_device,
            video_context,
            enumerator,
            processor,
            output_tex,
            output_view,
            in_w,
            in_h,
            out_w,
            out_h,
            format,
        })
    }

    pub(super) unsafe fn scale(
        &self,
        src_tex: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    ) -> Option<&windows::Win32::Graphics::Direct3D11::ID3D11Texture2D> {
        use std::mem::ManuallyDrop;
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::{
            ID3D11Resource, ID3D11VideoProcessorInputView, D3D11_TEX2D_VPIV,
            D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
            D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VPIV_DIMENSION_TEXTURE2D,
        };

        let src_res: ID3D11Resource = src_tex.cast().ok()?;
        let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut in_view: Option<ID3D11VideoProcessorInputView> = None;
        self.video_device
            .CreateVideoProcessorInputView(&src_res, &self.enumerator, &in_desc, Some(&mut in_view))
            .ok()?;
        let in_view = in_view?;

        let streams = [D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(in_view)),
            ..Default::default()
        }];
        let res =
            self.video_context
                .VideoProcessorBlt(&self.processor, &self.output_view, 0, &streams);
        // Explicitly release the ManuallyDrop COM reference to avoid leaking input views
        let [stream] = streams;
        let _ = ManuallyDrop::into_inner(stream.pInputSurface);

        res.ok()?;
        Some(&self.output_tex)
    }
}
