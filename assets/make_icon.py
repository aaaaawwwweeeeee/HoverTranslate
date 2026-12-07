"""生成 HoverTranslate 应用图标（多尺寸 ICO，32bpp BGRA，4x 超采样抗锯齿）。"""
import struct, os, math

SIZES = [16, 24, 32, 48, 64, 128, 256]

def lerp(a, b, t):
    return a + (b - a) * t

def rounded_rect_alpha(x, y, w, h, r):
    # 返回点 (x,y) 是否在圆角矩形内
    if x < 0 or y < 0 or x > w or y > h:
        return False
    cx = min(max(x, r), w - r)
    cy = min(max(y, r), h - r)
    dx = x - cx
    dy = y - cy
    return dx * dx + dy * dy <= r * r

def glyph_T(x, y):
    """白色字母 T 的覆盖测试（归一化坐标 0..1）"""
    bar_top, bar_bot = 0.26, 0.38
    stem_l, stem_r = 0.42, 0.58
    stem_bot = 0.76
    if bar_top <= y <= bar_bot and 0.24 <= x <= 0.76:
        return True
    if stem_l <= x <= stem_r and bar_top <= y <= stem_bot:
        return True
    return False

def render(size, ss=4):
    W = size * ss
    px = bytearray(size * size * 4)
    radius = W * 0.22
    for yy in range(size):
        for xx in range(size):
            r_acc = g_acc = b_acc = a_acc = 0
            for sy in range(ss):
                for sx in range(ss):
                    X = xx * ss + sx + 0.5
                    Y = yy * ss + sy + 0.5
                    inside = rounded_rect_alpha(X, Y, W - 1, W - 1, radius)
                    if not inside:
                        continue
                    # 垂直渐变：上浅下深
                    t = Y / W
                    r = lerp(0x4A, 0x1B, t)
                    g = lerp(0x8B, 0x4F, t)
                    b = lerp(0xF0, 0xC4, t)
                    nx, ny = X / W, Y / W
                    if glyph_T(nx, ny):
                        r, g, b = 255.0, 255.0, 255.0
                    r_acc += r; g_acc += g; b_acc += b; a_acc += 255
            n = ss * ss
            if a_acc == 0:
                continue
            cnt = a_acc / 255.0
            idx = (yy * size + xx) * 4
            px[idx + 0] = int(b_acc / cnt)      # B
            px[idx + 1] = int(g_acc / cnt)      # G
            px[idx + 2] = int(r_acc / cnt)      # R
            px[idx + 3] = int(a_acc / n)        # A
    return bytes(px)

def dib_entry(size):
    pixels = render(size)
    # BMP 头：BITMAPINFOHEADER，高度为 2*size（含 AND 掩码）
    header = struct.pack('<IiiHHIIiiII', 40, size, size * 2, 1, 32, 0, len(pixels), 0, 0, 0, 0)
    # 位图数据需自下而上
    rows = []
    stride = size * 4
    for y in range(size - 1, -1, -1):
        rows.append(pixels[y * stride:(y + 1) * stride])
    data = b''.join(rows)
    # AND 掩码：每行按 32bit 对齐，全 0（使用 alpha 通道）
    mask_stride = ((size + 31) // 32) * 4
    mask = b'\x00' * (mask_stride * size)
    return header + data + mask

def main():
    entries = []
    for s in SIZES:
        entries.append((s, dib_entry(s)))
    out = bytearray()
    out += struct.pack('<HHH', 0, 1, len(entries))
    offset = 6 + 16 * len(entries)
    for s, data in entries:
        w = 0 if s >= 256 else s
        h = 0 if s >= 256 else s
        out += struct.pack('<BBBBHHII', w, h, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    for _, data in entries:
        out += data
    path = os.path.join(os.path.dirname(__file__), 'app.ico')
    with open(path, 'wb') as f:
        f.write(out)
    print('wrote', path, len(out), 'bytes')

main()
