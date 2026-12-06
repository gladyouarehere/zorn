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
}

cell game { state: Game; caps: [window, sound]; }

fn player_start() -> Player { return Player { x: 2, y: 6 }; }
fn movement_speed() -> i64 { return 1; }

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

fn draw(inout s: Game) -> void {
    for y in 0usize..12usize {
        for x in 0usize..16usize {
            let mut r: u8 = 0;
            let mut g: u8 = 0;
            let mut b: u8 = 0;
            if y == 0 {
                if x > 0 && x <= cast<usize>(s.score) { r = 255; }
            } else if blocked(cast<i64>(x), cast<i64>(y)) {
                b = 255;
            } else if cast<i64>(x) == s.player.x && cast<i64>(y) == s.player.y {
                g = 255;
            } else if cast<i64>(x) == target_x(s.score) && y == 6 && s.score < 14 {
                r = 255;
                g = 255;
            }
            let i = (y * 16 + x) * 4;
            bytes_set(inout s.pixels, i, r);
            bytes_set(inout s.pixels, i + 1, g);
            bytes_set(inout s.pixels, i + 2, b);
            bytes_set(inout s.pixels, i + 3, 255);
        }
    }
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
    return Game {
        window: al_window_open(320, 240), sound: al_sound_open(),
        pixels: move pixels, tone: move tone, player: player_start(), score: 0,
        input_count: 0, last_key: 0, tone_chunks: 0,
        display_error: 0, sound_error: 0, dirty: true, closed: false,
    };
}

fn close_game(inout s: Game) caps [window, sound] -> void {
    al_window_close(s.window);
    al_sound_close(s.sound);
    s.closed = true;
}

fn game.step(inout s: Game, dt: f64) caps [window, sound] -> void {
    if s.closed { return; }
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
    if s.closed { return; }
    for _i in 0usize..4usize {
        if s.tone_chunks == 0 { break; }
        let result = al_sound_write(s.sound, in s.tone, 0usize, 4096usize);
        if result == 4096 { s.tone_chunks -= 1; }
        else if result == -11 { break; }
        else { s.sound_error = result; s.tone_chunks = 0; break; }
    }
    if s.dirty {
        draw(inout s);
        let result = al_window_present(s.window, in s.pixels, 16, 12);
        if result == 0 { s.dirty = false; }
        else if result != -11 { s.display_error = result; close_game(inout s); }
    }
}

fn game.destroy(inout s: Game) caps [window, sound] -> void {
    if !s.closed { close_game(inout s); }
}
