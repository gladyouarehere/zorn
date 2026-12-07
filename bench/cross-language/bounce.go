// Port of Are We Fast Yet's Bounce benchmark (MIT, see AWFY-LICENSE.md).
package main

const bounceBallCount = 100

type bounceBall struct {
	x, y, vx, vy int32
}

func bounceNext(seed *int32) int32 {
	*seed = (*seed*1309 + 13849) & 65535
	return *seed
}

func bounceAbs(v int32) int32 {
	if v < 0 {
		return -v
	}
	return v
}

func (b *bounceBall) advance() bool {
	b.x += b.vx
	b.y += b.vy
	bounced := false
	if b.x > 500 {
		b.x = 500
		b.vx = -bounceAbs(b.vx)
		bounced = true
	}
	if b.x < 0 {
		b.x = 0
		b.vx = bounceAbs(b.vx)
		bounced = true
	}
	if b.y > 500 {
		b.y = 500
		b.vy = -bounceAbs(b.vy)
		bounced = true
	}
	if b.y < 0 {
		b.y = 0
		b.vy = bounceAbs(b.vy)
		bounced = true
	}
	return bounced
}

func bounceKernel() int {
	var seed int32 = 74755
	var balls [bounceBallCount]bounceBall
	for i := range balls {
		balls[i] = bounceBall{
			x:  bounceNext(&seed) % 500,
			y:  bounceNext(&seed) % 500,
			vx: bounceNext(&seed)%300 - 150,
			vy: bounceNext(&seed)%300 - 150,
		}
	}
	bounces := 0
	for range 50 {
		for i := range balls {
			if balls[i].advance() {
				bounces++
			}
		}
	}
	return bounces
}
