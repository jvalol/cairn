//! cairn: a tower of blocks you take apart one at a time. See `specs/`.

mod grain;
mod hand;
mod knock;
mod rules;
mod tower;

use blitzkit::camera::Camera;
use blitzkit::collision::Ray;
use blitzkit::geometry::Geometry;
use blitzkit::keyboard::{KeyboardInput, KeyboardKey, KeyboardKeyState};
use blitzkit::mesh::{MeshData, Transform};
use blitzkit::mouse::{MouseButton, MouseInput};
use blitzkit::notice;
use blitzkit::physics::Shape;
use blitzkit::renderer::render_text::{RenderText, TextRenderer};
use blitzkit::renderer::scene::{MeshId, Scene, TextureId};
use blitzkit::renderer::Renderer;
use blitzkit::sound::SoundSystem;
use blitzkit::{start, Game};
use glam::{vec2, vec3, vec4, Quat, Vec2, Vec3};
use rules::{Phase, Run};

/// Where a ray first meets a block: the slab test, in the block's own frame.
fn hit_block(ray: &Ray, middle: Vec3, turn: Quat, half: Vec3) -> Option<f32> {
    let back = turn.inverse();
    let from = back * (ray.origin - middle);
    let way = back * ray.direction;

    let mut entry = f32::NEG_INFINITY;
    let mut exit = f32::INFINITY;

    for n in 0..3 {
        if way[n].abs() < 1e-6 {
            if from[n].abs() > half[n] {
                return None;
            }
            continue;
        }

        let (near, far) = ((-half[n] - from[n]) / way[n], (half[n] - from[n]) / way[n]);
        entry = entry.max(near.min(far));
        exit = exit.min(near.max(far));
    }

    if exit < entry.max(0.0) {
        None
    } else {
        Some(entry.max(0.0))
    }
}

/// Whether this run is only here to be photographed, for `refresh-screenshots`
/// in the project above.
fn staged() -> bool {
    std::env::args().any(|arg| arg == "--screenshot")
}

/// Takes a few blocks out for the camera and leaves one proud. See
/// `refresh-screenshots`.
///
/// The opening frame is a tower nobody has touched, which is a photograph of a
/// stack of wood. The game is the holes, so this takes three out, which the
/// rules reseat on top, and leaves a fourth drawn half out of a middle level.
///
/// The first attempt asked for 2.2 and nothing came out: `rules::CLEAR` is
/// what a block has to travel to be free of the tower, and the repo's own test
/// helper asks for `CLEAR + 1.0`. It read "0 out" and left three planks
/// hanging off the bottom.
///
/// Which blocks: an inner seat on a low level, which `rules`' own tests call
/// the one a tower can spare. An outer one is fatal and two from the same
/// level is half of it.
///
/// Done in one go rather than over real seconds, because the shutter is on a
/// timer and will not wait for a tower to settle between pulls.
fn pose(run: &mut Run) {
    let step = 1.0 / 120.0;
    let settle = |run: &mut Run, seconds: f32| {
        let mut at = 0.0;
        while at < seconds {
            run.step(step);
            at += step;
        }
    };

    for level in TAKEN_FROM {
        let which = level * tower::ACROSS + 1;
        let Some(along) = run.along(which) else {
            continue;
        };
        if !run.may_take(which) {
            continue;
        }

        run.grab(which, along);
        run.ask_for(rules::CLEAR + 1.0);
        let mut ticks = 0;
        while run.held().is_some() && ticks < 1200 {
            run.step(step);
            ticks += 1;
        }
        settle(run, 4.0);
    }

    // and one left drawn half out, still in the player's hand
    let which = LEFT_PROUD * tower::ACROSS + 1;
    if run.may_take(which) {
        if let Some(along) = run.along(which) {
            run.grab(which, along);
            run.ask_for(rules::CLEAR * 0.55);
            settle(run, 1.0);
            run.let_go();
            settle(run, 0.8);
        }
    }
}

/// Which levels the staged shot takes a block from, and which one it leaves a
/// block proud of. Low, and spread out, so the tower survives three.
const TAKEN_FROM: [usize; 3] = [1, 3, 5];
const LEFT_PROUD: usize = 6;

struct Cairn {
    /// Whether this run is held still to be photographed.
    held: bool,
    block_mesh: Option<MeshId>,
    floor_mesh: Option<MeshId>,
    /// One board of wood per kind, so a tower is not forty eight copies of the
    /// same plank.
    boards: Vec<TextureId>,
    run: Run,
    cursor: Vec2,
    /// Which block is under the cursor, and where the camera was looking from,
    /// worked out in `draw` where the camera is.
    picked: Option<usize>,
    /// Where the camera is looking, eased rather than set.
    looking: f32,
    /// The ray the cursor is pointing along, worked out in `draw` where the
    /// camera is.
    pointing: Option<Ray>,
    /// Where the camera is and which way it faces, so the ears can follow it.
    ears: Option<(Vec3, Vec3)>,
    /// How much sound is already queued and not yet played, in seconds.
    waiting: f32,
    /// Where along its own length the block in hand was when it was grabbed, so
    /// the cursor asks for a move rather than a place.
    grabbed_along: f32,
    /// The block in hand's length, and where it was when it was taken hold of.
    held_way: Vec3,
    held_from: Vec3,
    /// Why the last click did nothing, if it did nothing.
    refused: Option<&'static str>,
    camera_angle: f32,
    camera_up: f32,
    turning: bool,
    distance: f32,
    quitting: bool,
}

impl Cairn {
    /// `held` rather than a call to `staged()`, so that a picture test can
    /// ask for the photographed state without putting `--screenshot` in
    /// its own arguments. `main` passes what the arguments say.
    fn new(held: bool) -> Self {
        let mut run = Run::new();
        if held {
            pose(&mut run);
        }

        Self {
            held,
            block_mesh: None,
            floor_mesh: None,
            boards: Vec::new(),
            run,
            cursor: Vec2::ZERO,
            picked: None,
            // The sun travels towards -x and -z, so a camera at +x and +z has
            // the tower's shadow directly behind it and the floor reads as
            // empty. From round here it lies across the view.
            looking: tower::LEVELS as f32 * tower::HALF.y * 0.9,
            pointing: None,
            ears: None,
            waiting: 0.0,
            grabbed_along: 0.0,
            held_way: Vec3::X,
            held_from: Vec3::ZERO,
            refused: None,
            camera_angle: 2.5,
            camera_up: 0.35,
            turning: false,
            distance: 18.0,
            quitting: false,
        }
    }
}

impl Game for Cairn {
    /// The staged shot this game reads for itself.
    ///
    /// Declared because spec 0109 stops a run before the window on an option
    /// nothing declares. This one had been stopping since 2026-11-19 and
    /// nothing said so: `./refresh-screenshots` threw the status away and
    /// reported the picture as the one it already was.
    fn options(&self) -> blitzkit::Options {
        blitzkit::Options {
            says: "",
            each: &[blitzkit::Asked {
                name: "--screenshot",
                also: "",
                takes: "",
                says: "stage the shot this game's readme uses, and stop",
            }],
        }
    }

    fn load(&mut self, renderer: &mut Renderer) {
        self.block_mesh = Some(renderer.add_mesh(&MeshData::cube()));
        self.floor_mesh = Some(renderer.add_mesh(&MeshData::plane()));
        self.boards = grain::boards()
            .iter()
            .map(|board| renderer.add_texture(board))
            .collect();
    }

    fn initialize(
        &mut self,
        _geometry: &mut Geometry,
        _text_renderer: &mut TextRenderer,
        _sound_system: &SoundSystem,
        _window_size: (f32, f32),
    ) {
    }

    fn update(
        &mut self,
        dt: f32,
        geometry: &mut Geometry,
        text_renderer: &mut TextRenderer,
        sound_system: &SoundSystem,
    ) {
        if !self.held {
            self.run.step(dt);
        }

        self.waiting = (self.waiting - dt).max(0.0);

        if let Some((at, facing)) = self.ears {
            sound_system.set_listener(at, facing, Vec3::Y);

            for hit in self.run.knocks() {
                // The engine plays what it is given one sound after another, so
                // a collapse handed over whole is a collapse that is still being
                // heard once everything has stopped. What cannot be played while
                // it is still happening is not played at all.
                if !knock::room_for_another(self.waiting) {
                    break;
                }
                self.waiting += knock::SECONDS;

                // Placed a stride from the ears in the direction of the block
                // rather than where the block actually is. The engine's spatial
                // sound fades with one over the distance squared, in world
                // units, and this camera sits eighteen units back: a knock at
                // the tower came out at three thousandths of itself, which is
                // why none of them could be heard at all. The direction is what
                // carries the left and right, and the distance here is only
                // about how loud.
                let towards = (hit.at - at).normalize_or_zero();

                sound_system.queue_spatial(
                    knock::knock(knock::loudness(hit.force), knock::colour_of(hit.which)),
                    (at + towards * knock::EARSHOT).to_array(),
                );
            }
        }

        let saying = match self.run.phase() {
            Phase::Choosing => match self.refused {
                Some(why) => String::from(why),
                None => String::from("press on a block and drag to draw it out"),
            },
            Phase::Pulling => match self.run.slack() {
                // the drag has gone somewhere the block has not, which is what
                // a block that will not come feels like
                Some((came, asked)) if asked - came > 0.5 => {
                    String::from("it is not coming. something is on it")
                }
                _ => String::from("drawing it out. let go to leave it there"),
            },
            Phase::Settling => String::from("waiting to see"),
            Phase::Over => format!(
                "it came down. {} out. space to build it again",
                self.run.out()
            ),
        };

        text_renderer.reset();
        let lines: Vec<RenderText> = vec![
            format!(
                "{} out, standing {} levels",
                self.run.out(),
                self.run.levels()
            ),
            saying,
            String::from("right-drag turns and tilts, scroll zooms"),
        ]
        .into_iter()
        .enumerate()
        .map(|(line, text)| RenderText {
            position: vec2(20.0, 20.0 + line as f32 * 24.0),
            text,
            size: 14.0,
            ..Default::default()
        })
        .collect();

        // the readout goes on a panel, so it reads over the scene rather than
        // into it. See blitzkit's spec 0038.
        geometry.reset();
        if let Some(frame) = notice::framing_all(&lines) {
            for quad in frame.iter() {
                geometry.push_quad(quad);
            }
        }

        for line in lines {
            text_renderer.push_render_text(line);
        }
    }

    fn draw(&mut self, scene: &mut Scene, camera: &mut Camera) {
        let (block, floor) = match (self.block_mesh, self.floor_mesh) {
            (Some(block), Some(floor)) => (block, floor),
            _ => return,
        };

        scene.push_colored(
            floor,
            &Transform::at(Vec3::ZERO).with_scale(Vec3::splat(rules::GROUND)),
            vec4(0.17, 0.19, 0.22, 1.0),
        );

        let drawing = self.run.held();
        for (which, body) in self.run.blocks().iter().enumerate() {
            let Shape::Block { half } = body.shape else {
                continue;
            };

            // The wood carries the colour now, so this is only a tint: every
            // other level a shade apart, so which way a level runs is something
            // you can see rather than work out.
            let level = (body.position.y / (tower::HALF.y * 2.0)) as usize;
            let mut colour = if level.is_multiple_of(2) {
                vec4(1.0, 1.0, 1.0, 1.0)
            } else {
                vec4(0.88, 0.85, 0.82, 1.0)
            };

            if drawing == Some(which) {
                colour = vec4(0.95, 0.45, 0.25, 1.0);
            } else if self.picked == Some(which) && self.run.may_take(which) {
                colour = (colour + vec4(0.22, 0.22, 0.22, 0.0)).min(vec4(1.0, 1.0, 1.0, 1.0));
            }

            let board = self
                .boards
                .get(grain::worn_by(which))
                .copied()
                .unwrap_or(TextureId::WHITE);

            scene.push_textured(
                block,
                board,
                &Transform::at(body.position)
                    .with_rotation(body.orientation)
                    .with_scale(half * 2.0),
                colour,
                16.0,
            );
        }

        // Eased towards where the tower is rather than set to it. Read
        // straight, the height jumps about by whole levels while a tower is
        // coming down and takes the camera with it.
        let want = self.run.levels() as f32 * tower::HALF.y * 0.9;
        self.looking += (want - self.looking) * 0.02;
        camera.target = vec3(0.0, self.looking, 0.0);
        camera.position = hand::eye(
            camera.target,
            self.camera_angle,
            self.camera_up,
            self.distance,
        );
        self.ears = Some((camera.position, camera.target - camera.position));

        let ray = camera.ray_through(self.cursor);
        self.pointing = Some(ray);

        // The block in hand follows wherever the cursor is pointing, worked out
        // here because this is where the camera is.
        if self.run.held().is_some() {
            if let Some(along) =
                hand::along_the_line(ray.origin, ray.direction, self.held_from, self.held_way)
            {
                self.run.ask_for(along - self.grabbed_along);
            }
        }
        self.picked =
            self.run
                .blocks()
                .iter()
                .enumerate()
                .filter_map(|(which, body)| match body.shape {
                    Shape::Block { half } => hit_block(&ray, body.position, body.orientation, half)
                        .map(|away| (away, which)),
                    Shape::Sphere { .. } => None,
                })
                .min_by(|one, other| one.0.total_cmp(&other.0))
                .map(|(_, which)| which);
    }

    fn process_keyboard(&mut self, input: KeyboardInput) {
        let held = input.state == KeyboardKeyState::Pressed;
        match input.key {
            KeyboardKey::Space if held => {
                self.run = Run::new();
                self.refused = None;
            }
            KeyboardKey::Escape => self.quitting = held,
            _ => (),
        }
    }

    fn process_mouse(&mut self, input: MouseInput) {
        match input.button {
            MouseButton::Right => self.turning = input.is_pressed(),
            MouseButton::Left if input.is_pressed() => {
                self.refused = None;

                let Some(which) = self.picked else {
                    return;
                };
                if !self.run.may_take(which) {
                    self.refused = Some("that one is holding up the top. try lower down");
                    return;
                }

                let body = self.run.blocks()[which];
                let Some(way) = self.run.along(which) else {
                    return;
                };

                let Some(ray) = self.pointing else {
                    return;
                };
                let Some(along) =
                    hand::along_the_line(ray.origin, ray.direction, body.position, way)
                else {
                    self.refused =
                        Some("that one is pointing straight at you. walk round a little");
                    return;
                };

                self.grabbed_along = along;
                self.held_way = way;
                self.held_from = body.position;
                self.run.grab(which, way);
            }
            MouseButton::Left => self.run.let_go(),
            _ => (),
        }
    }

    fn cursor_moved(&mut self, position: Vec2) {
        self.cursor = position;
    }

    fn mouse_motion(&mut self, delta: Vec2) {
        if self.turning {
            self.camera_angle += delta.x * 0.005;
            self.camera_up = (self.camera_up - delta.y * 0.004).clamp(hand::LOWEST, hand::HIGHEST);
        }
    }

    fn mouse_wheel(&mut self, delta: Vec2) {
        self.distance = (self.distance - delta.y * 0.05).clamp(7.0, 34.0);
    }

    fn is_quitting(&self) -> bool {
        self.quitting
    }

    fn focus_changed(&mut self, _focus: bool) {}
}

fn main() {
    start("cairn", Box::new(Cairn::new(staged())));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How big the picture is: the engine's own size, said once there and
    /// read here, per its spec 0062.
    const WIDE: u32 = blitzkit::picture::SIZE.0;
    const TALL: u32 = blitzkit::picture::SIZE.1;

    /// The tower with three blocks drawn out, held against a picture of
    /// it. Spec 0005.
    ///
    /// **The staging was already here.** `--screenshot` draws a block out
    /// of levels 1, 3 and 5 and leaves one proud of level 6, because a
    /// tower nobody has touched is a photograph of a setup. That is the
    /// frame `refresh-screenshots` takes, so this holds the picture that
    /// is already on show.
    ///
    /// The pose runs on `Run`'s own fixed step inside `new`, before
    /// anything is drawn, so there is no `update` here at all: a `dt` of
    /// nought would only ease the camera, and the camera is already where
    /// `new` put it.
    #[test]
    fn the_tower_drawn_out_looks_right() {
        let reference =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pictures/drawn-out.png");

        blitzkit::picture::drawn_looks_right(&reference, (WIDE, TALL), |renderer| {
            let mut game = Cairn::new(true);
            let mut geometry = Geometry::new();
            let mut text = TextRenderer::new();
            let sound = SoundSystem::new();
            let mut scene = Scene::new();
            let mut camera = Camera::new();

            game.load(renderer);
            game.initialize(&mut geometry, &mut text, &sound, (WIDE as f32, TALL as f32));
            game.draw(&mut scene, &mut camera);

            (scene, camera)
        });
    }
}
