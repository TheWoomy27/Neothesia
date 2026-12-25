use std::time::Duration;

use midi_file::{MidiFile, MidiNote, midly::Smf};
use neothesia_core::{
    config::{ColorSchemaV1, Config},
    dpi::{LogicalSize, PhysicalSize},
    piano_layout::{KeyboardLayout, KeyboardRange, Sizing},
    render::{
        GlowRenderer, GuidelineRenderer, KeyboardRenderer, NoteLabels, QuadRenderer,
        QuadRendererFactory, TextRenderer, TextRendererFactory, WaterfallRenderer,
    },
};
use wasm_bindgen::prelude::*;
use wgpu_jumpstart::{Gpu, Surface, TransformUniform, Uniform};

const USER_KEY_COLORS: ColorSchemaV1 = ColorSchemaV1 {
    base: (127, 127, 127),
    dark: (76, 76, 76),
};

/// Height above the keyboard in a full screen 1080p window of the desktop app
const DESKTOP_FALL_HEIGHT: f32 = 1080.0 * 0.8;

struct SongView {
    file: MidiFile,
    hidden_tracks: Vec<usize>,

    waterfall: WaterfallRenderer,
    guidelines: GuidelineRenderer,
    note_labels: Option<NoteLabels>,

    /// Visible notes, sorted by start
    notes: Vec<MidiNote>,
    longest_note: Duration,
}

impl SongView {
    /// Notes that are held down at `time`
    fn notes_at(&self, time: f32) -> impl Iterator<Item = &MidiNote> {
        let time = Duration::from_secs_f32(time.max(0.0));
        let from = time.saturating_sub(self.longest_note);

        let first = self.notes.partition_point(|n| n.start < from);
        let last = self.notes.partition_point(|n| n.start <= time);

        self.notes[first..last].iter().filter(move |n| n.end > time)
    }
}

#[wasm_bindgen]
pub struct View {
    gpu: Gpu,
    surface: Surface,
    transform: Uniform<TransformUniform>,
    config: Config,
    size: PhysicalSize<u32>,
    scale: f32,
    /// As set in the desktop app, before it is adapted to this screen
    animation_speed: f32,

    text_factory: TextRendererFactory,
    text: TextRenderer,
    quads_bg: QuadRenderer,
    quads_fg: QuadRenderer,
    glow: GlowRenderer,
    keyboard: KeyboardRenderer,

    song: Option<SongView>,
    /// Color id of the file note held on each key, used to detect changes
    held_by_file: Vec<Option<usize>>,
}

#[wasm_bindgen]
impl View {
    pub async fn create(
        canvas: web_sys::HtmlCanvasElement,
        width: u32,
        height: u32,
        scale: f32,
    ) -> Result<View, JsError> {
        console_error_panic_hook::set_once();

        // The desktop app falls back to system fonts here, but browsers don't share theirs
        neothesia_core::font_system::font_system()
            .borrow_mut()
            .db_mut()
            .set_sans_serif_family("Roboto");

        // Browsers offer WebGPU only on https and localhost, so always use WebGL
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::GL;
        let instance = wgpu::Instance::new(desc);
        let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas))?;
        let gpu = Gpu::new(instance, Some(&surface)).await?;
        let surface = Surface::new(&gpu.device, surface, gpu.texture_format, width, height);

        let transform = Uniform::new(
            &gpu.device,
            TransformUniform::default(),
            wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
        );

        let config = Config::new();
        let size = PhysicalSize::new(width, height);
        let layout = keyboard_layout(&config, size.to_logical(scale as f64));

        let text_factory = TextRendererFactory::new(&gpu);
        let quads = QuadRendererFactory::new(&gpu, &transform);

        let mut view = View {
            text: text_factory.new_renderer(),
            quads_bg: quads.new_renderer(),
            quads_fg: quads.new_renderer(),
            glow: GlowRenderer::new(&gpu, &transform, &layout),
            held_by_file: vec![None; layout.keys.len()],
            keyboard: KeyboardRenderer::new(layout),
            song: None,
            text_factory,
            gpu,
            surface,
            transform,
            animation_speed: config.animation_speed(),
            config,
            size,
            scale,
        };
        view.resize(width, height, scale, 0.0);
        Ok(view)
    }

    /// `covered` is how much of the top is hidden behind the controls, in css pixels
    pub fn resize(&mut self, width: u32, height: u32, scale: f32, covered: f32) {
        self.size = PhysicalSize::new(width.max(1), height.max(1));
        self.scale = scale;

        // Show as much of the song ahead as on a desktop, whatever the screen size
        let fall_height = self.size.height as f32 * 0.8 - covered * scale;
        let ratio = (fall_height / DESKTOP_FALL_HEIGHT).max(0.1);
        self.config
            .set_animation_speed(self.animation_speed * ratio);

        self.surface
            .resize_swap_chain(self.size.width, self.size.height);
        self.transform
            .data
            .update(self.size.width as f32, self.size.height as f32, scale);
        self.transform.update(&self.gpu.queue);

        let logical = self.logical_size();
        let layout = keyboard_layout(&self.config, logical);
        self.keyboard.set_layout(layout.clone());
        self.keyboard.position_on_bottom_of_parent(logical.height);

        if let Some(song) = &mut self.song {
            song.guidelines.set_layout(layout.clone());
            song.guidelines.set_pos(*self.keyboard.pos());
            song.waterfall.resize(&self.config, layout);
            song.waterfall
                .pipeline()
                .set_speed(&self.gpu.queue, self.config.animation_speed());
            if let Some(labels) = &mut song.note_labels {
                labels.set_pos(*self.keyboard.pos());
            }
        }
    }

    /// Settings shared with the desktop app, call `resize` afterwards. `colors` holds base and dark rgb per track.
    pub fn set_appearance(
        &mut self,
        animation_speed: f32,
        first_key: u8,
        last_key: u8,
        colors: &[u8],
    ) {
        self.animation_speed = animation_speed;
        self.config.set_piano_range_start(first_key);
        self.config.set_piano_range_end(last_key);

        let colors: Vec<_> = colors
            .chunks_exact(6)
            .map(|c| ColorSchemaV1 {
                base: (c[0], c[1], c[2]),
                dark: (c[3], c[4], c[5]),
            })
            .collect();
        if !colors.is_empty() {
            self.config.set_color_schema(colors);
        }

        // The key count may have changed
        let layout = keyboard_layout(&self.config, self.logical_size());
        self.held_by_file = vec![None; layout.keys.len()];
        self.glow = GlowRenderer::new(&self.gpu, &self.transform, &layout);
        self.keyboard = KeyboardRenderer::new(layout);
        self.keyboard
            .position_on_bottom_of_parent(self.logical_size().height);
        self.rebuild_song();
    }

    pub fn load_song(&mut self, midi: &[u8], hidden_tracks: Vec<usize>) -> Result<(), JsError> {
        let smf = Smf::parse(midi)?;
        let file = MidiFile::from_smf("", &smf).map_err(|err| JsError::new(&err))?;
        self.song = Some(self.build_song(file, hidden_tracks));
        Ok(())
    }

    pub fn close_song(&mut self) {
        self.song = None;
    }

    pub fn set_hidden_tracks(&mut self, hidden_tracks: Vec<usize>) {
        if let Some(song) = &mut self.song
            && song.hidden_tracks != hidden_tracks
        {
            song.hidden_tracks = hidden_tracks;
            self.rebuild_song();
        }
    }

    pub fn set_note_labels(&mut self, show: bool) {
        self.config.set_note_labels(show);
        self.rebuild_song();
    }

    pub fn user_note(&mut self, note: u8, is_on: bool) {
        if !self.keyboard.range().contains(note) {
            return;
        }
        let id = (note - self.keyboard.range().start()) as usize;
        self.keyboard.key_states_mut()[id].set_pressed_by_user(is_on, &USER_KEY_COLORS);
        self.keyboard.invalidate_quad_cache();
    }

    pub fn release_user_notes(&mut self) {
        for key in self.keyboard.key_states_mut() {
            key.set_pressed_by_user(false, &USER_KEY_COLORS);
        }
        self.keyboard.invalidate_quad_cache();
    }

    /// Draw one frame. `time` is the song position in seconds, negative during the lead-in.
    pub fn frame(&mut self, time: f32, delta: f32) {
        self.update(time, Duration::from_secs_f32(delta.clamp(0.0, 0.1)));
        self.render();
    }
}

impl View {
    fn logical_size(&self) -> LogicalSize<f32> {
        self.size.to_logical(self.scale as f64)
    }

    fn rebuild_song(&mut self) {
        if let Some(song) = self.song.take() {
            self.song = Some(self.build_song(song.file, song.hidden_tracks));
        }
    }

    fn build_song(&self, file: MidiFile, hidden_tracks: Vec<usize>) -> SongView {
        let layout = self.keyboard.layout().clone();
        let pos = *self.keyboard.pos();

        let waterfall = WaterfallRenderer::new(
            &self.gpu,
            &file.tracks,
            &hidden_tracks,
            &self.config,
            &self.transform,
            layout.clone(),
        );
        let guidelines = GuidelineRenderer::new(
            layout,
            pos,
            self.config.vertical_guidelines(),
            self.config.horizontal_guidelines(),
            file.measures.clone(),
        );
        let note_labels = self.config.note_labels().then(|| {
            NoteLabels::new(
                pos,
                waterfall.notes(),
                self.config.waterfall_note_naming(),
                self.text_factory.new_renderer(),
            )
        });

        let mut notes: Vec<MidiNote> = file
            .tracks
            .iter()
            .filter(|track| !hidden_tracks.contains(&track.track_id))
            .flat_map(|track| track.notes.iter())
            .filter(|note| note.channel != 9)
            .cloned()
            .collect();
        notes.sort_by_key(|note| note.start);
        let longest_note = notes.iter().map(|n| n.duration).max().unwrap_or_default();

        SongView {
            file,
            hidden_tracks,
            waterfall,
            guidelines,
            note_labels,
            notes,
            longest_note,
        }
    }

    fn update_held_keys(&mut self, time: f32) {
        let mut held = vec![None; self.held_by_file.len()];
        if let Some(song) = &self.song {
            let range = self.keyboard.range();
            for note in song.notes_at(time).filter(|n| range.contains(n.note)) {
                held[(note.note - range.start()) as usize] = Some(note.track_color_id);
            }
        }

        if held == self.held_by_file {
            return;
        }

        let schema = self.config.color_schema();
        for (key, color_id) in self.keyboard.key_states_mut().iter_mut().zip(&held) {
            match color_id {
                Some(id) => key.pressed_by_file_on(&schema[id % schema.len()]),
                None => key.pressed_by_file_off(),
            }
        }
        self.keyboard.invalidate_quad_cache();
        self.held_by_file = held;
    }

    fn update(&mut self, time: f32, delta: Duration) {
        self.quads_bg.clear();
        self.quads_fg.clear();
        self.update_held_keys(time);

        let speed = self.config.animation_speed();
        let logical = self.logical_size();

        if let Some(song) = &mut self.song {
            song.waterfall.update(time);
            song.guidelines
                .update(&mut self.quads_bg, speed, self.scale, time, logical);
            if let Some(labels) = &mut song.note_labels {
                labels.update(self.size, self.scale, &self.keyboard, speed, time);
            }
        }

        self.keyboard.update(&mut self.quads_fg, &mut self.text);

        self.glow.clear();
        let y = self.keyboard.pos().y;
        let layout = self.keyboard.layout();
        for (key, state) in layout.keys.iter().zip(self.keyboard.key_states()) {
            if let Some(color) = state.pressed_by_file() {
                self.glow
                    .push(key.id(), *color, key.x(), y, key.width(), delta);
            }
        }
        self.glow.prepare();

        self.quads_bg.prepare();
        self.quads_fg.prepare();
        self.text.update(self.size, self.scale);
    }

    fn render(&mut self) {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Timeout => return,
            _ => {
                self.surface.configure();
                return;
            }
        };
        let view = frame.texture.create_view(&Default::default());
        let background = wgpu_jumpstart::Color::from(self.config.background_color());

        {
            let rpass = self
                .gpu
                .encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Web view"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(background.into_linear_wgpu_color()),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            let mut rpass = wgpu_jumpstart::RenderPass::new(rpass, frame.texture.size());

            self.quads_bg.render(&mut rpass);
            if let Some(song) = &mut self.song {
                song.waterfall.render(&mut rpass);
                if let Some(labels) = &mut song.note_labels {
                    labels.render(&mut rpass);
                }
            }
            self.quads_fg.render(&mut rpass);
            self.glow.render(&mut rpass);
            self.text.render(&mut rpass);
        }

        self.gpu.submit();
        self.gpu.queue.present(frame);
        self.text_factory.end_frame();
    }
}

fn keyboard_layout(config: &Config, size: LogicalSize<f32>) -> KeyboardLayout {
    let range = KeyboardRange::new(config.piano_range());
    let key_width = size.width / range.white_count() as f32;
    KeyboardLayout::from_range(Sizing::new(key_width, size.height * 0.2), range)
}
