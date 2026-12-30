//! Nuvio: the last picture a window showed, laid over its next ones, so that a page can fade into another.

use std::cell::Cell;
use std::slice;

use anyhow::{Context, Result};
use windows::Win32::Graphics::{
    Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
    Direct3D11::{
        D3D11_BIND_SHADER_RESOURCE, D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE,
        D3D11_BLEND_OP_ADD, D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
        ID3D11BlendState, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader,
        ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
    },
};

/// How the last picture lies over the frame that is drawn next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LastFrame {
    /// Take the picture that is on screen now. Otherwise the one taken before is used again.
    pub take: bool,
    /// How much of the new frame is seen, from 0 to 1.
    pub shown: f32,
    /// The colour both pages lie on.
    pub ground: [f32; 3],
}

thread_local! {
    static NEXT: Cell<Option<LastFrame>> = const { Cell::new(None) };
}

/// Lays the last picture over the next frame that this thread draws. It has to be asked for again for
/// every frame. A page can be drawn twice before it is shown, as when a key goes up at once: the picture
/// that the first one asked to take is still taken.
pub fn lay_last_frame(mut over: LastFrame) {
    over.take |= NEXT.take().is_some_and(|before| before.take);
    NEXT.set(Some(over));
}

pub(crate) fn asked() -> Option<LastFrame> {
    NEXT.take()
}

#[repr(C)]
pub(crate) struct Params {
    ground: [f32; 3],
    shown: f32,
}

/// What draws it, made when it is first asked for.
pub(crate) struct LastFramePainter {
    vertex: ID3D11VertexShader,
    fragment: ID3D11PixelShader,
    blend: ID3D11BlendState,
    params: Option<ID3D11Buffer>,
    picture: Option<Picture>,
}

struct Picture {
    view: Option<ID3D11ShaderResourceView>,
    size: (u32, u32),
}

impl LastFramePainter {
    pub(crate) fn new(
        device: &ID3D11Device,
        vertex: ID3D11VertexShader,
        fragment: ID3D11PixelShader,
        params: Option<ID3D11Buffer>,
    ) -> Result<Self> {
        let mut desc = D3D11_BLEND_DESC::default();
        let target = &mut desc.RenderTarget[0];
        target.BlendEnable = true.into();
        (target.BlendOp, target.BlendOpAlpha) = (D3D11_BLEND_OP_ADD, D3D11_BLEND_OP_ADD);
        (target.SrcBlend, target.SrcBlendAlpha) = (D3D11_BLEND_ONE, D3D11_BLEND_ONE);
        (target.DestBlend, target.DestBlendAlpha) = (D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA);
        target.RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
        let mut blend = None;
        unsafe { device.CreateBlendState(&desc, Some(&mut blend))? };
        Ok(Self {
            vertex,
            fragment,
            blend: blend.context("no blend state")?,
            params,
            picture: None,
        })
    }

    /// Copies `shown`, which is the picture on screen.
    pub(crate) fn take(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        shown: &ID3D11Texture2D,
    ) -> Result<()> {
        self.picture = None;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { shown.GetDesc(&mut desc) };
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
        (desc.CPUAccessFlags, desc.MiscFlags) = (0, 0);
        let (mut copy, mut view) = (None, None);
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut copy))? };
        let copy: ID3D11Texture2D = copy.context("no texture")?;
        unsafe {
            context.CopyResource(&copy, shown);
            device.CreateShaderResourceView(&copy, None, Some(&mut view))?;
        }
        self.picture = Some(Picture {
            view,
            size: (desc.Width, desc.Height),
        });
        Ok(())
    }

    /// Draws it over what is in `target`, unless the window has another size by now.
    pub(crate) fn draw(
        &self,
        context: &ID3D11DeviceContext,
        target: &Option<ID3D11RenderTargetView>,
        size: (u32, u32),
        over: LastFrame,
        fill: impl Fn(&ID3D11Buffer, &[Params]) -> Result<()>,
    ) -> Result<()> {
        let (Some(picture), Some(params)) = (&self.picture, &self.params) else {
            return Ok(());
        };
        if picture.size != size {
            return Ok(());
        }
        let shown = over.shown.clamp(0., 1.);
        fill(
            params,
            &[Params {
                ground: over.ground,
                shown,
            }],
        )?;
        unsafe {
            // Without the depth of the quads, which has nothing to say about this one.
            context.OMSetRenderTargets(Some(slice::from_ref(target)), None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.fragment, None);
            context.OMSetBlendState(&self.blend, None, 0xFFFFFFFF);
            context.PSSetConstantBuffers(2, Some(slice::from_ref(&self.params)));
            context.PSSetShaderResources(0, Some(slice::from_ref(&picture.view)));
            context.Draw(4, 0);
            context.PSSetShaderResources(0, Some(&[None]));
        }
        Ok(())
    }

    /// Lets go of the picture, which is as large as the window.
    pub(crate) fn drop_picture(&mut self) {
        self.picture = None;
    }
}
