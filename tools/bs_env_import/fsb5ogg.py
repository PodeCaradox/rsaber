"""Converts FMOD sound banks (FSB5) with Vorbis audio, as used by Unity AudioClips, into
Ogg Vorbis files. The audio isn't re-encoded, the Vorbis packets are only put into an
Ogg container again.

FSB5 doesn't contain the Vorbis setup header (codebooks), only its CRC32. The setup
headers are taken from the UnityPlayer.dll of the own Beat Saber installation, which
contains the setup headers of the FMOD Vorbis encoder.
"""

import re
import struct
import zlib

FSB5_VORBIS = 15
CHUNK_VORBISDATA = 11
FREQUENCIES = {1: 8000, 2: 11000, 3: 11025, 4: 16000, 5: 22050, 6: 24000, 7: 32000, 8: 44100, 9: 48000}

# FMOD Vorbis block sizes.
BLOCKSIZE_SHORT = 256
BLOCKSIZE_LONG = 2048

MAX_SETUP_HEADER_SIZE = 32768
PAGE_TARGET_SIZE = 4096

_REV_BITS = bytes(int("{:08b}".format(i)[::-1], 2) for i in range(256))


def ogg_crc(data):
    # Ogg CRC32 (polynomial 0x04C11DB7, not reflected, no init and final xor), computed with
    # zlib's reflected CRC32 on bit reversed bytes.
    raw = zlib.crc32(data.translate(_REV_BITS), 0xFFFFFFFF) ^ 0xFFFFFFFF
    return int("{:032b}".format(raw)[::-1], 2)


class SetupHeaders:
    """Vorbis setup headers found in a binary (e.g. UnityPlayer.dll), looked up by CRC32."""

    def __init__(self, path):
        self.data = open(path, "rb").read()
        self.starts = [m.start() for m in re.finditer(rb"\x05vorbis", self.data)]
        self.cache = {}

    def lookup(self, crc):
        if crc in self.cache:
            return self.cache[crc]

        for start in self.starts:
            end_limit = min(len(self.data), start + MAX_SETUP_HEADER_SIZE)
            value = 0
            # Running CRC32 over growing lengths.
            for end in range(start, end_limit):
                value = zlib.crc32(self.data[end:end + 1], value)
                if value == crc:
                    header = self.data[start:end + 1]
                    self.cache[crc] = header
                    return header

        self.cache[crc] = None
        return None


def read_mode_blockflags(setup):
    """Block flags of the modes, read backwards from the end of the setup header (the modes
    are the last part of the header)."""

    bits = int.from_bytes(setup, "little")
    total = len(setup) * 8

    # Framing bit: the last set bit.
    framing = bits.bit_length() - 1
    if framing < 0:
        raise ValueError("Empty setup header")

    def field(pos, n):
        return (bits >> pos) & ((1 << n) - 1)

    best = None
    count = 0

    while True:
        pos = framing - 41 * (count + 1)
        if pos < 0:
            break

        if field(pos + 1, 16) != 0 or field(pos + 17, 16) != 0 or field(pos + 33, 8) > 63:
            break

        count += 1

        if pos >= 6 and field(pos - 6, 6) + 1 == count:
            best = count

        if count >= 64:
            break

    if best is None:
        raise ValueError("Unable to read the modes of the setup header")

    return [field(framing - 41 * (best - i), 1) for i in range(best)]


def ilog(value):
    return value.bit_length()


def build_page(header_type, granule, serial, sequence, packets):
    lacing = bytearray()
    for packet in packets:
        n = len(packet)
        lacing.extend(b"\xff" * (n // 255))
        lacing.append(n % 255)

    header = struct.pack("<4sBBqIIIB", b"OggS", 0, header_type, granule, serial, sequence, 0, len(lacing)) + bytes(lacing)
    body = b"".join(packets)
    page = bytearray(header + body)
    struct.pack_into("<I", page, 22, ogg_crc(bytes(page)))
    return bytes(page)


def parse_fsb5(fsb):
    if fsb[:4] != b"FSB5":
        raise ValueError("Not a FSB5 sound bank")

    version, num_samples, sample_headers_size, name_table_size, data_size, mode = struct.unpack_from("<IIIIII", fsb, 4)
    if mode != FSB5_VORBIS:
        raise ValueError("Unsupported FSB5 codec %d (only Vorbis)" % mode)

    header_size = 0x3C if version == 1 else 0x40
    pos = header_size
    samples = []

    for _ in range(num_samples):
        raw, = struct.unpack_from("<Q", fsb, pos)
        pos += 8

        next_chunk = raw & 1
        frequency = FREQUENCIES.get((raw >> 1) & 0xF, 44100)
        channels = ((raw >> 5) & 1) + 1
        data_offset = ((raw >> 6) & 0xFFFFFFF) * 16
        sample_count = (raw >> 34) & 0x3FFFFFFF
        crc = None

        while next_chunk:
            chunk, = struct.unpack_from("<I", fsb, pos)
            next_chunk = chunk & 1
            chunk_size = (chunk >> 1) & 0xFFFFFF
            chunk_type = (chunk >> 25) & 0x7F
            chunk_data = fsb[pos + 4:pos + 4 + chunk_size]
            pos += 4 + chunk_size

            if chunk_type == 1:
                channels = chunk_data[0]
            elif chunk_type == 2:
                frequency, = struct.unpack_from("<I", chunk_data, 0)
            elif chunk_type == CHUNK_VORBISDATA:
                crc, = struct.unpack_from("<I", chunk_data, 0)

        samples.append([frequency, channels, data_offset, sample_count, crc])

    data_start = header_size + sample_headers_size + name_table_size
    for i, sample in enumerate(samples):
        end = samples[i + 1][2] if i + 1 < len(samples) else data_size
        sample.append(fsb[data_start + sample[2]:data_start + end])

    return samples


def fsb5_to_ogg(fsb, setup_headers, serial=0x52534252):
    """Converts the first sample of a FSB5 Vorbis sound bank to Ogg Vorbis (bytes)."""

    frequency, channels, _, sample_count, crc, data = parse_fsb5(fsb)[0]
    if crc is None:
        raise ValueError("Vorbis data chunk missing")

    setup = setup_headers.lookup(crc)
    if setup is None:
        raise ValueError("Vorbis setup header 0x%08x not found" % crc)

    blockflags = read_mode_blockflags(setup)
    mode_bits = ilog(len(blockflags) - 1)

    blocksizes = (ilog(BLOCKSIZE_LONG - 1) << 4) | ilog(BLOCKSIZE_SHORT - 1)
    ident = b"\x01vorbis" + struct.pack("<IBIiiiBB", 0, channels, frequency, 0, 0, 0, blocksizes, 1)
    vendor = b"rsaber fsb5ogg"
    comment = b"\x03vorbis" + struct.pack("<I", len(vendor)) + vendor + struct.pack("<I", 0) + b"\x01"

    pages = [
        build_page(0x02, 0, serial, 0, [ident]),
        build_page(0x00, 0, serial, 1, [comment, setup]),
    ]

    # Audio packets: u16 size + data.

    packets = []
    pos = 0
    while pos + 2 <= len(data):
        size, = struct.unpack_from("<H", data, pos)
        if size == 0:
            break
        packets.append(data[pos + 2:pos + 2 + size])
        pos += 2 + size

    sequence = 2
    granule = 0
    prev_blocksize = None
    page_packets = []
    page_size = 0
    page_segments = 0

    for index, packet in enumerate(packets):
        mode = (packet[0] >> 1) & ((1 << mode_bits) - 1) if mode_bits else 0
        blocksize = BLOCKSIZE_LONG if mode < len(blockflags) and blockflags[mode] else BLOCKSIZE_SHORT

        if prev_blocksize is not None:
            granule += prev_blocksize // 4 + blocksize // 4
        prev_blocksize = blocksize

        segments = len(packet) // 255 + 1
        if page_packets and (page_segments + segments > 255 or page_size >= PAGE_TARGET_SIZE):
            pages.append(build_page(0x00, page_granule, serial, sequence, page_packets))
            sequence += 1
            page_packets = []
            page_size = 0
            page_segments = 0

        page_packets.append(packet)
        page_size += len(packet)
        page_segments += segments
        page_granule = min(granule, sample_count) if index + 1 == len(packets) else granule

    if page_packets:
        pages.append(build_page(0x04, min(granule, sample_count), serial, sequence, page_packets))

    return b"".join(pages), sample_count / frequency
