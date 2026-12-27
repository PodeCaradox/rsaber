"""Decoder for crunched DXT5 textures (TextureFormat DXT5Crunched, the variant of the "crn" format
used by Unity): the blocks of one mip level as plain DXT5."""

import struct


class _Bits:
    def __init__(self, data):
        self.data, self.pos = data, 0

    def bits(self, count):
        out = 0
        for _ in range(count):
            byte = self.data[self.pos >> 3] if (self.pos >> 3) < len(self.data) else 0
            out = (out << 1) | ((byte >> (7 - (self.pos & 7))) & 1)
            self.pos += 1
        return out

    def symbol(self, model):
        """Next symbol of a canonical Huffman code {(length, code): symbol}."""
        code = 0
        for length in range(1, 17):
            code = (code << 1) | self.bits(1)
            symbol = model.get((length, code))
            if symbol is not None:
                return symbol
        raise ValueError("Invalid crunched texture")


def _huffman(sizes):
    model, code = {}, 0
    for length in range(1, 17):
        for symbol, size in enumerate(sizes):
            if size == length:
                model[(length, code)] = symbol
                code += 1
        code <<= 1
    return model


# Order in which the lengths of the code length codes are stored. 17, 18: runs of zeros, 19, 20:
# repeats of the last length.
_LENGTH_ORDER = (17, 18, 19, 20, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15, 16)
_RUNS = {17: (3, 3), 18: (7, 11), 19: (2, 3), 20: (6, 7)}  # Extra bits, shortest run


def _read_model(bits):
    count = bits.bits(14)
    if count == 0:
        return {}
    lengths = [0] * 21
    for symbol in _LENGTH_ORDER[:bits.bits(5)]:
        lengths[symbol] = bits.bits(3)
    lengths, sizes = _huffman(lengths), []
    while len(sizes) < count:
        symbol = bits.symbol(lengths)
        if symbol <= 16:
            sizes.append(symbol)
        else:
            extra, shortest = _RUNS[symbol]
            sizes += [0 if symbol <= 18 else sizes[-1]] * (bits.bits(extra) + shortest)
    return _huffman(sizes)


def decode_dxt5(data, level=0):
    """(width, height, DXT5 blocks) of a mip level."""
    if data[:2] != b"Hx":
        raise ValueError("Not a crunched texture")
    u24 = lambda pos: int.from_bytes(data[pos:pos + 3], "big")
    width, height, levels, faces, fmt = struct.unpack_from(">HHBBB", data, 12)
    if fmt != 2 or faces != 1 or level >= levels:
        raise ValueError("Crunched format {} is not supported".format(fmt))
    # Palettes of the color and alpha end points and selectors: (offset, size, count).
    palettes = [(u24(p), u24(p + 3), struct.unpack_from(">H", data, p + 6)[0]) for p in (33, 41, 49, 57)]
    tables_size, tables_offset = struct.unpack_from(">H", data, 65)[0], u24(67)
    offsets = list(struct.unpack_from(">{}I".format(levels), data, 70)) + [len(data)]

    bits = _Bits(data[tables_offset:tables_offset + tables_size])
    references, color_ends, color_selectors, alpha_ends, alpha_selectors = (_read_model(bits) for _ in range(5))

    def palette(index):
        offset, size, count = palettes[index]
        return _Bits(data[offset:offset + size]), count

    bits, count = palette(0)
    models = _read_model(bits), _read_model(bits)
    colors, c = [], [0] * 6
    for _ in range(count):
        for i, (model, mask) in enumerate(((0, 31), (1, 63), (0, 31)) * 2):
            c[i] = (c[i] + bits.symbol(models[model])) & mask
        colors.append((c[2] | c[1] << 5 | c[0] << 11) | (c[5] | c[4] << 5 | c[3] << 11) << 16)

    bits, count = palette(1)
    model, selectors, s = _read_model(bits), [], 0
    for _ in range(count):
        for shift in range(0, 32, 4):
            s ^= bits.symbol(model) << shift
        selectors.append(((s ^ (s << 1)) & 0xAAAAAAAA) | ((s >> 1) & 0x55555555))

    bits, count = palette(2)
    model, alphas, a, b = _read_model(bits), [], 0, 0
    for _ in range(count):
        a = (a + bits.symbol(model)) & 255
        b = (b + bits.symbol(model)) & 255
        alphas.append(a | b << 8)

    bits, count = palette(3)
    model, alpha_sel, linear = _read_model(bits), [], [0, 0]
    order = (0, 2, 3, 4, 5, 6, 7, 1)  # Linear index -> index of DXT5
    for _ in range(count):
        value = 0
        for half in range(2):
            for shift in range(0, 24, 6):
                linear[half] ^= bits.symbol(model) << shift
            for i in range(8):
                value |= order[(linear[half] >> (3 * i)) & 7] << (3 * i + 24 * half)
        alpha_sel.append(value)

    w, h = max(1, width >> level), max(1, height >> level)
    bw, bh = (w + 3) // 4, (h + 3) // 4
    bits = _Bits(data[offsets[level]:offsets[level + 1]])
    out = bytearray(bw * bh * 16)
    row = [[0, 0, 0] for _ in range((bw + 1) & ~1)]  # Reference, color and alpha end points of the row above
    color = alpha = group = 0
    for y in range((bh + 1) & ~1):
        for x in range((bw + 1) & ~1):
            if not y & 1 and not x & 1:
                group = bits.symbol(references)
            above = row[x]
            if y & 1:
                reference = above[0]
            else:
                reference = group & 3
                above[0] = (group >> 2) & 3
                group >>= 4
            if reference == 0:
                color = (color + bits.symbol(color_ends)) % len(colors)
                alpha = (alpha + bits.symbol(alpha_ends)) % len(alphas)
                above[1:] = color, alpha
            elif reference == 1:
                above[1:] = color, alpha
            else:
                color, alpha = above[1:]
            c_sel, a_sel = bits.symbol(color_selectors), bits.symbol(alpha_selectors)
            if x < bw and y < bh:
                struct.pack_into("<Q2I", out, (y * bw + x) * 16, alphas[alpha] | alpha_sel[a_sel] << 16, colors[color], selectors[c_sel])
    return w, h, bytes(out)
