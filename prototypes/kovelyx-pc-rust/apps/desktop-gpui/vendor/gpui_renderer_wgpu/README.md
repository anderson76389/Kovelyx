# gpui_renderer_wgpu 0.3.0, with shared pictures, a last frame and exact places

This is the published crate (Apache-2.0, `LICENSE-APACHE`) without its lockfile, `Cargo.toml.orig`, benchmark
and the dependency of that. GPUI draws with it on Linux. The changes are marked with `Nuvio:`.

- `src/cosmic_text_system.rs` lets the app select Noto Color Emoji explicitly for emoji in
  stream labels. Like an icon font it has no Latin `m`.
- `src/shared_picture.rs` is new. An image of GPUI's can stand for a picture that another graphics API drew
  into a DMA-BUF of the same card. The atlas then makes that memory a texture instead of uploading bytes.
- `src/wgpu_atlas.rs` asks it for each new image, and `push_texture` is cut in two for that.
- `src/wgpu_renderer.rs` keeps hold of the pictures it shows until the card is done with them, so that nobody
  draws into them meanwhile.
- `src/wgpu_context.rs` says which card GPUI uses.
- `src/last_frame.rs` is new. It lays the last picture of the window over the next ones, so that a page can
  fade into another. `draw` in `src/wgpu_renderer.rs` calls it, and the window can be read from for it.
- `src/exact.rs` is new. A picture that grows or moves slowly, like the banner behind a page that is pulled, is
  drawn where it is and not on the next whole pixel, and it can fade out towards its bottom.
  `write_instances` asks it, and the shader of the pictures knows them by `pad`.
- `dithered` in `src/shaders.wgsl` takes the place of the dither of GPUI's gradients, which showed bands over
  dark pictures.
- `src/title_bar.rs` is new. Where the app draws its own title bar it is laid out below the pages, and this puts
  it first as the frame is shown. `draw` calls it, too.
- `src/settle.rs` is new. The atlas gives back memory on a thread that could outlive the driver when the app closed.
  `schedule_reclaim_poll_with` in `src/wgpu_atlas.rs` counts it, and the app waits for it at its end.

libmpv draws the player's picture that way (`src/shared_video.rs`). Images without a registered picture take
the same path as before.

When GPUI is updated: copy the new crate, apply the marked changes again and keep the version in step with
`gpui`.
