"""Minimal FLAC writer with VERBATIM subframes, written from the FLAC format specification (RFC 9639).

The vectors only need a FLAC input whose decoded samples are known exactly; real encoders' subframe choices do not
matter for that, and this keeps the vectors independent of libFLAC's version.
"""

import hashlib

RATE_CODES = {88200: 0b0001, 176400: 0b0010, 192000: 0b0011, 8000: 0b0100, 16000: 0b0101, 22050: 0b0110,
              24000: 0b0111, 32000: 0b1000, 44100: 0b1001, 48000: 0b1010, 96000: 0b1011}
BITS_CODES = {8: 0b001, 12: 0b010, 16: 0b100, 20: 0b101, 24: 0b110, 32: 0b111}
BLOCK_CODES = {192: 0b0001, 576: 0b0010, 1152: 0b0011, 2304: 0b0100, 4608: 0b0101, 256: 0b1000, 512: 0b1001,
               1024: 0b1010, 2048: 0b1011, 4096: 0b1100, 8192: 0b1101, 16384: 0b1110, 32768: 0b1111}


class Bits:
    def __init__(self):
        self.acc, self.n, self.out = 0, 0, bytearray()

    def put(self, value, width):
        for i in range(width - 1, -1, -1):
            self.acc = self.acc << 1 | ((value >> i) & 1)
            self.n += 1
            if self.n == 8:
                self.out.append(self.acc)
                self.acc, self.n = 0, 0

    def align(self):
        while self.n:
            self.put(0, 1)


def crc8(data):
    crc = 0
    for b in data:
        crc ^= b
        for _ in range(8):
            crc = ((crc << 1) ^ 0x07) & 0xFF if crc & 0x80 else (crc << 1) & 0xFF
    return crc


def crc16(data):
    crc = 0
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x8005) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


def utf8_number(n):
    """FLAC's UTF-8-like coding of the frame number."""
    if n < 0x80:
        return bytes([n])
    for length in range(2, 8):
        if n < 1 << (5 * length + 1):
            break
    out = []
    for _ in range(length - 1):
        out.append(0x80 | (n & 0x3F))
        n >>= 6
    first = ((0xFF << (8 - length)) & 0xFF) | n
    return bytes([first] + out[::-1])


def write_flac(samples, rate, bits, channels, block_size, md5_body):
    """FLAC stream of interleaved `samples`, fixed block size, independent channels, VERBATIM subframes."""
    frames = len(samples) // channels
    out = bytearray(b"fLaC")
    si = Bits()
    si.put(block_size, 16)
    si.put(block_size, 16)
    si.put(0, 24)
    si.put(0, 24)
    si.put(rate, 20)
    si.put(channels - 1, 3)
    si.put(bits - 1, 5)
    si.put(frames, 36)
    streaminfo = bytes(si.out) + hashlib.md5(md5_body).digest()
    out += bytes([0x80, 0, 0, len(streaminfo)]) + streaminfo  # last metadata block, type 0
    for fi, start in enumerate(range(0, frames, block_size)):
        n = min(block_size, frames - start)
        h = Bits()
        h.put(0b11111111111110, 14)
        h.put(0, 1)
        h.put(0, 1)  # fixed block size
        if n == block_size and n in BLOCK_CODES:
            bcode, extra = BLOCK_CODES[n], b""
        elif n <= 256:
            bcode, extra = 0b0110, bytes([n - 1])
        else:
            bcode, extra = 0b0111, (n - 1).to_bytes(2, "big")
        h.put(bcode, 4)
        h.put(RATE_CODES[rate], 4)
        h.put(channels - 1, 4)
        h.put(BITS_CODES[bits], 3)
        h.put(0, 1)
        header = bytes(h.out) + utf8_number(fi) + extra
        header += bytes([crc8(header)])
        body = Bits()
        for c in range(channels):
            body.put(0, 1)
            body.put(0b000001, 6)  # VERBATIM
            body.put(0, 1)  # no wasted bits
            for f in range(start, start + n):
                body.put(samples[f * channels + c] & ((1 << bits) - 1), bits)
        body.align()
        frame = header + bytes(body.out)
        out += frame + crc16(frame).to_bytes(2, "big")
    return bytes(out)


def streaminfo_md5(flac_bytes):
    """The MD5 field of a FLAC file's STREAMINFO block."""
    assert flac_bytes[:4] == b"fLaC" and flac_bytes[4] & 0x7F == 0
    return flac_bytes[8 + 18:8 + 34]
