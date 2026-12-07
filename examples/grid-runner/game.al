// Collect the yellow square with the arrow keys. The red strip shows the score.
struct Window { unused: u8 }
struct SoundStream { unused: u8 }

extern "C" fn al_window_open(width: u32, height: u32) caps [window] -> Handle<Window>;
extern "C" fn al_window_next(h: Handle<Window>) caps [window] -> i64;
extern "C" fn al_window_present(h: Handle<Window>, in pixels: Bytes, width: u32, height: u32) caps [window] -> i64;
extern "C" fn al_window_close(h: Handle<Window>) caps [window] -> bool;
extern "C" fn al_sound_open() caps [sound] -> Handle<SoundStream>;
extern "C" fn al_sound_write(h: Handle<SoundStream>, in pcm: Bytes, start: usize, count: usize) caps [sound] -> i64;
extern "C" fn al_sound_close(h: Handle<SoundStream>) caps [sound] -> bool;

// What a tile shows. The floor lies under every tile. Where several roles cover
// one tile, the earlier role in `top_role` is drawn: the HUD row lies over the
// top wall row, and the player lies over the pickup.
enum Role { Floor, Hud, Wall, Player, Pickup }

struct Color { r: u8, g: u8, b: u8 }

// The named appearance of each role. An unlit HUD square uses `floor`.
struct Look { floor: Color, hud: Color, wall: Color, player: Color, pickup: Color }

// Everything one frame is drawn from.
struct Scene { player_x: i64, player_y: i64, score: u32, look: Look }

// The answer to "what is shown at tile (x, y)" for the last frame the window
// accepted. `layers` has bit `1 << role` set for every role covering the tile;
// `role` and `color` are what was drawn there. `frame` is zero before the first
// accepted frame.
struct Pick { frame: u64, inside: bool, role: Role, layers: u32, color: Color }

// The whole last accepted frame, one role and 0xRRGGBB color per tile.
struct Tiles { frame: u64, roles: [[Role; 16]; 12], rgb: [[u32; 16]; 12] }

struct Player { x: i64, y: i64 }
struct Game {
    window: Handle<Window>,
    sound: Handle<SoundStream>,
    pixels: Bytes,
    tone: Bytes,
    player: Player,
    score: u32,
    input_count: u32,
    last_key: i64,
    tone_chunks: u32,
    display_error: i64,
    sound_error: i64,
    dirty: bool,
    closed: bool,
    look: Look,
    shown: Scene,
    frames: u64,
}

cell game { state: Game; caps: [window, sound]; }

fn player_start() -> Player { return Player { x: 2, y: 6 }; }
fn movement_speed() -> i64 { return 1; }

fn rgb(r: u8, g: u8, b: u8) -> Color { return Color { r: r, g: g, b: b }; }

fn default_look() -> Look {
    return Look {
        floor: rgb(0, 0, 0), hud: rgb(255, 0, 0), wall: rgb(0, 0, 255),
        player: rgb(0, 255, 0), pickup: rgb(255, 255, 0),
    };
}

fn blocked(x: i64, y: i64) -> bool {
    return x < 1 || x > 14 || y < 2 || y > 10 || (x == 8 && y >= 3 && y <= 8 && y != 6);
}

fn target_x(score: u32) -> i64 {
    if score % 2 == 0 { return 5; }
    return 12;
}

fn move_player(inout s: Game, dx: i64, dy: i64) -> void {
    for _i in 0i64..movement_speed() {
        if s.score >= 14 { return; }
        let x = s.player.x + dx;
        let y = s.player.y + dy;
        if blocked(x, y) { return; }
        s.player.x = x;
        s.player.y = y;
        s.dirty = true;
        if x == target_x(s.score) && y == 6 {
            s.score += 1;
            s.tone_chunks = 4;
        }
    }
}

// The appearance used for the next frame.
fn appearance(in s: Game) -> Look { return s.look; }

fn scene_now(in s: Game) -> Scene {
    return Scene { player_x: s.player.x, player_y: s.player.y, score: s.score, look: appearance(in s) };
}

fn role_bit(role: Role) -> u32 { return 1u32 << cast<u32>(role); }

// The single tile classification rule, used for drawing and for picking.
fn layers_at(in v: Scene, x: i64, y: i64) -> u32 {
    let mut layers = role_bit(Role::Floor);
    if y == 0 { layers |= role_bit(Role::Hud); }
    if blocked(x, y) { layers |= role_bit(Role::Wall); }
    if x == v.player_x && y == v.player_y { layers |= role_bit(Role::Player); }
    if x == target_x(v.score) && y == 6 && v.score < 14 { layers |= role_bit(Role::Pickup); }
    return layers;
}

fn top_role(layers: u32) -> Role {
    if layers & role_bit(Role::Hud) != 0 { return Role::Hud; }
    if layers & role_bit(Role::Wall) != 0 { return Role::Wall; }
    if layers & role_bit(Role::Player) != 0 { return Role::Player; }
    if layers & role_bit(Role::Pickup) != 0 { return Role::Pickup; }
    return Role::Floor;
}

fn role_color(in v: Scene, role: Role, x: i64) -> Color {
    if role == Role::Hud {
        if x > 0 && x <= cast<i64>(v.score) { return v.look.hud; }
        return v.look.floor;
    }
    if role == Role::Wall { return v.look.wall; }
    if role == Role::Player { return v.look.player; }
    if role == Role::Pickup { return v.look.pickup; }
    return v.look.floor;
}

fn same_color(a: Color, b: Color) -> bool { return a.r == b.r && a.g == b.g && a.b == b.b; }

fn same_look(in a: Look, in b: Look) -> bool {
    return same_color(a.floor, b.floor) && same_color(a.hud, b.hud) && same_color(a.wall, b.wall)
        && same_color(a.player, b.player) && same_color(a.pickup, b.pickup);
}

fn draw(inout pixels: Bytes, in v: Scene) -> void {
    for y in 0usize..12usize {
        for x in 0usize..16usize {
            let c = role_color(in v, top_role(layers_at(in v, cast<i64>(x), cast<i64>(y))), cast<i64>(x));
            let i = (y * 16 + x) * 4;
            bytes_set(inout pixels, i, c.r);
            bytes_set(inout pixels, i + 1, c.g);
            bytes_set(inout pixels, i + 2, c.b);
            bytes_set(inout pixels, i + 3, 255);
        }
    }
}

fn game.pick(in s: Game, x: i64, y: i64) -> Pick {
    let inside = s.frames > 0 && x >= 0 && x < 16 && y >= 0 && y < 12;
    let mut layers: u32 = 0;
    if inside { layers = layers_at(in s.shown, x, y); }
    let role = top_role(layers);
    let mut color = rgb(0, 0, 0);
    if inside { color = role_color(in s.shown, role, x); }
    return Pick { frame: s.frames, inside: inside, role: role, layers: layers, color: color };
}

fn game.tiles(in s: Game) -> Tiles {
    let mut roles = [[Role::Floor; 16]; 12];
    let mut colors = [[0u32; 16]; 12];
    if s.frames > 0 {
        for y in 0usize..12usize {
            for x in 0usize..16usize {
                let role = top_role(layers_at(in s.shown, cast<i64>(x), cast<i64>(y)));
                let c = role_color(in s.shown, role, cast<i64>(x));
                roles[y][x] = role;
                colors[y][x] = (cast<u32>(c.r) << 16u32) | (cast<u32>(c.g) << 8u32) | cast<u32>(c.b);
            }
        }
    }
    return Tiles { frame: s.frames, roles: roles, rgb: colors };
}

fn game.init() caps [window, sound] -> Game {
    let mut pixels = bytes_new();
    for _i in 0usize..768usize { bytes_push(inout pixels, 0); }
    let mut tone = bytes_new();
    for i in 0usize..1024usize {
        let mut high: u8 = 8;
        if i % 109usize >= 54usize { high = 248; }
        bytes_push(inout tone, 0);
        bytes_push(inout tone, high);
        bytes_push(inout tone, 0);
        bytes_push(inout tone, high);
    }
    let start = player_start();
    return Game {
        window: al_window_open(320, 240), sound: al_sound_open(),
        pixels: move pixels, tone: move tone, player: start, score: 0,
        input_count: 0, last_key: 0, tone_chunks: 0,
        display_error: 0, sound_error: 0, dirty: true, closed: false,
        look: default_look(),
        shown: Scene { player_x: start.x, player_y: start.y, score: 0, look: default_look() },
        frames: 0,
    };
}

fn close_game(inout s: Game) caps [window, sound] -> void {
    al_window_close(s.window);
    al_sound_close(s.sound);
    s.closed = true;
}

fn read_input(inout s: Game) caps [window, sound] -> void {
    for _i in 0usize..32usize {
        let event = al_window_next(s.window);
        if event <= 0 {
            if event != -11 {
                s.display_error = event;
                close_game(inout s);
            }
            break;
        }
        let kind = event >> 48u32;
        let key = (event >> 24u32) & 16777215;
        if kind == 4 {
            close_game(inout s);
            break;
        } else if kind == 5 {
            s.display_error = -key;
            close_game(inout s);
            break;
        } else if kind == 1 && (key == 79 || key == 80 || key == 81 || key == 82) {
            s.input_count += 1;
            s.last_key = key;
            if key == 79 { move_player(inout s, 1, 0); }
            else if key == 80 { move_player(inout s, -1, 0); }
            else if key == 81 { move_player(inout s, 0, 1); }
            else { move_player(inout s, 0, -1); }
        }
    }
}

fn play_tone(inout s: Game) caps [sound] -> void {
    for _i in 0usize..4usize {
        if s.tone_chunks == 0 { break; }
        let result = al_sound_write(s.sound, in s.tone, 0usize, 4096usize);
        if result == 4096 { s.tone_chunks -= 1; }
        else if result == -11 { break; }
        else { s.sound_error = result; s.tone_chunks = 0; break; }
    }
}

// Present a frame after the game moved, or when the appearance differs from the
// one last shown, so an edited color appears without any input.
fn show(inout s: Game) caps [window, sound] -> void {
    let scene = scene_now(in s);
    if !s.dirty && s.frames > 0 && same_look(in scene.look, in s.shown.look) { return; }
    draw(inout s.pixels, in scene);
    let result = al_window_present(s.window, in s.pixels, 16, 12);
    if result == 0 {
        s.dirty = false;
        s.shown = scene;
        s.frames += 1;
    } else if result != -11 { s.display_error = result; close_game(inout s); }
}

fn game.step(inout s: Game, dt: f64) caps [window, sound] -> void {
    if s.closed { return; }
    read_input(inout s);
    if s.closed { return; }
    play_tone(inout s);
    show(inout s);
}

fn game.destroy(inout s: Game) caps [window, sound] -> void {
    if !s.closed { close_game(inout s); }
}
