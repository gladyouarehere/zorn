// Port of Are We Fast Yet's Bounce benchmark (MIT, see AWFY-LICENSE.md).
#[derive(Clone, Copy, Default)]
struct Ball {
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
}

fn next_random(seed: &mut i32) -> i32 {
    *seed = (*seed * 1309 + 13849) & 65535;
    *seed
}

impl Ball {
    fn advance(&mut self) -> bool {
        self.x += self.vx;
        self.y += self.vy;
        let mut bounced = false;
        if self.x > 500 {
            self.x = 500;
            self.vx = -self.vx.abs();
            bounced = true;
        }
        if self.x < 0 {
            self.x = 0;
            self.vx = self.vx.abs();
            bounced = true;
        }
        if self.y > 500 {
            self.y = 500;
            self.vy = -self.vy.abs();
            bounced = true;
        }
        if self.y < 0 {
            self.y = 0;
            self.vy = self.vy.abs();
            bounced = true;
        }
        bounced
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn awfy_kernel(_size: u32) -> u64 {
    let mut seed = 74755;
    let mut balls = [Ball::default(); 100];
    for ball in &mut balls {
        *ball = Ball {
            x: next_random(&mut seed) % 500,
            y: next_random(&mut seed) % 500,
            vx: next_random(&mut seed) % 300 - 150,
            vy: next_random(&mut seed) % 300 - 150,
        };
    }
    let mut bounces = 0i32;
    for _ in 0..50 {
        for ball in &mut balls {
            if ball.advance() {
                bounces += 1;
            }
        }
    }
    bounces as u64
}
