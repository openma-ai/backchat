//! Live, ordered backdrop filtering. All image processing stays on the GPU.
use crate::{BackdropBlur, DevicePixels, Size};
use metal::*;
use std::{ffi::c_void, mem};

pub(super) struct BackdropFilter {
    device: Device,
    gaussian: ComputePipelineState,
    composite: RenderPipelineState,
    textures: Option<(Texture, Texture)>,
}
impl BackdropFilter {
    pub(super) fn new(device: &Device, library: &Library) -> Self {
        let kernel = library
            .get_function("backdrop_gaussian", None)
            .expect("backdrop Gaussian shader");
        let gaussian = device
            .new_compute_pipeline_state_with_function(&kernel)
            .expect("backdrop Gaussian pipeline");
        let descriptor = RenderPipelineDescriptor::new();
        descriptor.set_label("live backdrop composite");
        descriptor.set_vertex_function(Some(
            &library.get_function("backdrop_vertex", None).unwrap(),
        ));
        descriptor.set_fragment_function(Some(
            &library.get_function("backdrop_fragment", None).unwrap(),
        ));
        let attachment = descriptor.color_attachments().object_at(0).unwrap();
        attachment.set_pixel_format(MTLPixelFormat::BGRA8Unorm);
        attachment.set_blending_enabled(true);
        // Interpolate both premultiplied color and alpha with the current
        // backdrop. Element opacity must not turn filtering into source-over.
        attachment.set_source_rgb_blend_factor(MTLBlendFactor::BlendColor);
        attachment.set_destination_rgb_blend_factor(MTLBlendFactor::OneMinusBlendColor);
        attachment.set_source_alpha_blend_factor(MTLBlendFactor::BlendAlpha);
        attachment.set_destination_alpha_blend_factor(MTLBlendFactor::OneMinusBlendAlpha);
        let composite = device
            .new_render_pipeline_state(&descriptor)
            .expect("backdrop composite pipeline");
        Self {
            device: device.clone(),
            gaussian,
            composite,
            textures: None,
        }
    }
    pub(super) fn draw(
        &mut self,
        command: &CommandBufferRef,
        drawable: &MetalDrawableRef,
        viewport: Size<DevicePixels>,
        blur: &BackdropBlur,
    ) {
        let width = i32::from(viewport.width).max(1) as u64;
        let height = i32::from(viewport.height).max(1) as u64;
        if self
            .textures
            .as_ref()
            .is_none_or(|(a, _)| a.width() != width || a.height() != height)
        {
            let desc = TextureDescriptor::new();
            desc.set_texture_type(MTLTextureType::D2);
            desc.set_pixel_format(MTLPixelFormat::RGBA16Float);
            desc.set_width(width);
            desc.set_height(height);
            desc.set_storage_mode(MTLStorageMode::Private);
            desc.set_usage(MTLTextureUsage::ShaderRead | MTLTextureUsage::ShaderWrite);
            self.textures = Some((
                self.device.new_texture(&desc),
                self.device.new_texture(&desc),
            ));
        }
        let (horizontal, vertical) = self.textures.as_ref().unwrap();
        let sigma = blur.sigma.0.max(0.01);
        let radius = (sigma * 3.).ceil() as usize;
        let weights: Vec<f32> = (0..=radius)
            .map(|i| (-0.5 * (i as f32 / sigma).powi(2)).exp())
            .collect();
        let total = weights[0] + 2. * weights.iter().skip(1).sum::<f32>();
        // Linear sampling combines neighboring taps exactly. No CPU image read,
        // cached screenshot, or private platform compositor is involved.
        let pairs: Vec<[f32; 2]> = (1..=radius)
            .step_by(2)
            .map(|i| {
                let a = weights[i];
                let b = weights.get(i + 1).copied().unwrap_or(0.);
                [i as f32 + b / (a + b), (a + b) / total]
            })
            .collect();
        for (input, output, direction) in [
            (drawable.texture(), horizontal.as_ref(), [1., 0.]),
            (horizontal.as_ref(), vertical.as_ref(), [0., 1.]),
        ] {
            let encoder = command.new_compute_command_encoder();
            encoder.set_compute_pipeline_state(&self.gaussian);
            encoder.set_texture(0, Some(input));
            encoder.set_texture(1, Some(output));
            let config = [
                pairs.len() as f32,
                direction[0],
                direction[1],
                weights[0] / total,
            ];
            encoder.set_bytes(
                0,
                mem::size_of_val(&config) as u64,
                config.as_ptr() as *const c_void,
            );
            encoder.set_bytes(
                1,
                mem::size_of_val(pairs.as_slice()) as u64,
                pairs.as_ptr() as *const c_void,
            );
            encoder.dispatch_threads(MTLSize::new(width, height, 1), MTLSize::new(16, 16, 1));
            encoder.end_encoding();
        }
        let clip = blur.bounds.intersect(&blur.content_mask.bounds);
        let x = clip.origin.x.0.floor().max(0.) as u64;
        let y = clip.origin.y.0.floor().max(0.) as u64;
        let right = clip.right().0.ceil().max(0.).min(width as f32) as u64;
        let bottom = clip.bottom().0.ceil().max(0.).min(height as f32) as u64;
        if right <= x || bottom <= y {
            return;
        }
        let encoder = super::new_command_encoder(command, drawable, viewport, |attachment| {
            attachment.set_load_action(MTLLoadAction::Load)
        });
        encoder.set_render_pipeline_state(&self.composite);
        encoder.set_fragment_texture(0, Some(vertical));
        let tint: crate::Rgba = blur.tint.into();
        let tint = [tint.r * tint.a, tint.g * tint.a, tint.b * tint.a, tint.a];
        encoder.set_fragment_bytes(
            0,
            mem::size_of_val(&tint) as u64,
            tint.as_ptr() as *const c_void,
        );
        let opacity = blur.opacity.clamp(0., 1.);
        encoder.set_blend_color(opacity, opacity, opacity, opacity);
        encoder.set_scissor_rect(MTLScissorRect {
            x,
            y,
            width: right - x,
            height: bottom - y,
        });
        encoder.draw_primitives(MTLPrimitiveType::Triangle, 0, 3);
        encoder.end_encoding();
    }
}
