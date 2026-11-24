"""Draws the bundled camera backgrounds (app/assets/backgrounds), our own pictures, so no
licence question: soft gradients with out-of-focus lights, 1280x720 JPEG.
    venv/bin/pip install pillow && venv/bin/python backgrounds.py app/assets/backgrounds"""
import random, sys
from PIL import Image, ImageDraw, ImageFilter

W, H = 1280, 720
def gradient(top, bottom):
    img = Image.new('RGB', (W, H))
    d = ImageDraw.Draw(img)
    for y in range(H):
        t = y / (H - 1)
        d.line([(0, y), (W, y)], fill=tuple(int(a + (b - a) * t) for a, b in zip(top, bottom)))
    return img
def lights(img, colours, n, rmin, rmax, blur, seed):
    rnd = random.Random(seed)
    layer = Image.new('RGBA', (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    for _ in range(n):
        x, y, r = rnd.randrange(W), rnd.randrange(H), rnd.randrange(rmin, rmax)
        c = rnd.choice(colours)
        d.ellipse([x - r, y - r, x + r, y + r], fill=c + (rnd.randrange(60, 150),))
    layer = layer.filter(ImageFilter.GaussianBlur(blur))
    return Image.alpha_composite(img.convert('RGBA'), layer).convert('RGB')
out = sys.argv[1]
lights(gradient((24, 32, 72), (196, 110, 80)), [(255, 200, 140), (255, 160, 120), (180, 190, 255)], 40, 20, 70, 10, 1).save(f'{out}/dusk.jpg', quality=85)
lights(gradient((214, 200, 182), (150, 132, 112)), [(255, 236, 200), (255, 250, 235)], 12, 60, 160, 40, 2).save(f'{out}/studio.jpg', quality=85)
lights(gradient((32, 70, 48), (110, 150, 80)), [(220, 240, 160), (255, 255, 210), (140, 200, 120)], 50, 15, 60, 12, 3).save(f'{out}/forest.jpg', quality=85)
