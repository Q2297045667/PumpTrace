"""Inspect PumpTrace's last save checkpoint before starting a stopped server."""

import argparse
import json
import os
import stat
import struct
import sys
import tempfile
import zlib
from pathlib import Path
from uuid import UUID

DATA = Path('plugins/data/PumpTrace')
MAX_BYTES = 16 * 1024 * 1024
MAX_PLAYERS = 64


def directory(path):
    # Do not traverse a symlink in a world or plugin data path either.
    for part in reversed((path, *path.parents)):
        try:
            mode = part.lstat().st_mode
        except FileNotFoundError:
            return False
        if not stat.S_ISDIR(mode):
            raise ValueError('not a directory')
    return True


def read_regular(path, since=None):
    try:
        info = path.lstat()
    except FileNotFoundError:
        return None
    if not stat.S_ISREG(info.st_mode) or info.st_size > MAX_BYTES:
        if since is None:
            raise ValueError('invalid checkpoint file')
        return None
    if since is not None and info.st_mtime_ns < since:
        return None

    def opener(name, flags):
        return os.open(name, flags | getattr(os, 'O_NOFOLLOW', 0) | getattr(os, 'O_NONBLOCK', 0))

    with open(path, 'rb', opener=opener) as file:
        if not os.path.samestat(info, os.fstat(file.fileno())):
            raise ValueError('file replaced')
        data = file.read(info.st_size + 1)
        if len(data) != info.st_size or os.fstat(file.fileno()).st_mtime_ns != info.st_mtime_ns:
            raise ValueError('file changed')
    return data, info.st_mtime_ns


def truncated(data):
    if not data:
        return True
    if len(data) <= 10 or data[:3] != b'\x1f\x8b\x08' or data[3] & 0xe0:
        return False
    # Validate the complete gzip header. A partial header alone is ambiguous.
    flags = data[3]
    offset = 10
    if flags & 4:
        offset += 2 + int.from_bytes(data[10:12], 'little')
    for flag in (8, 16):
        if flags & flag:
            end = data.find(b'\0', offset)
            if end < 0:
                return False
            offset = end + 1
    if flags & 2:
        check = zlib.crc32(data[:offset]) & 0xffff
        if data[offset:offset + 2] != check.to_bytes(2, 'little'):
            return False
        offset += 2
    stream = zlib.decompressobj(-zlib.MAX_WBITS)
    try:
        plain = stream.decompress(memoryview(data)[offset:], MAX_BYTES + 1)
    except zlib.error:
        return False
    if len(plain) > MAX_BYTES or stream.unconsumed_tail:
        return False
    if not stream.eof:
        # A valid dynamic block may still be reading its Huffman tables when
        # the save stops. zlib checks the block type and the three counts
        # after 17 bits, before it can yield any NBT bytes.
        dynamic_header = len(data) - offset >= 3 and (data[offset] & 6) == 4
        return bool(plain) or dynamic_header
    # A gzip decoder can report "not EOF" even when the available portion
    # of the trailer already contradicts CRC32 or the uncompressed size.
    trailer = struct.pack('<II', zlib.crc32(plain), len(plain))
    return len(stream.unused_data) < len(trailer) and trailer.startswith(stream.unused_data)


def unique_keys(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError('duplicate key')
    return obj


def valid_uuid(value):
    return isinstance(value, str) and len(value) == 36 and str(UUID(value)) == value


def check(world):
    if not directory(DATA):
        return 0
    evidence = DATA / 'truncated.json'
    evidence.unlink(missing_ok=True)
    file = read_regular(DATA / 'checkpoint.json')
    if file is None:
        return 0
    raw, since = file
    checkpoint = json.loads(raw.decode('utf-8'), object_pairs_hook=unique_keys)
    if not isinstance(checkpoint, dict) or not valid_uuid(checkpoint.get('id')):
        raise ValueError('invalid checkpoint')
    players = checkpoint.get('players')
    if not isinstance(players, dict) or len(players) > MAX_PLAYERS or not all(map(valid_uuid, players)):
        raise ValueError('invalid checkpoint participants')
    saves = world / 'players' / 'data'
    if not directory(saves):
        return 0
    damaged = []
    for player in sorted(players):
        save = read_regular(saves / (player + '.dat'), since)
        if save is not None and truncated(save[0]):
            damaged.append(player)
    if not damaged:
        return 0
    fd, name = tempfile.mkstemp(prefix='.truncated-', dir=DATA)
    try:
        with os.fdopen(fd, 'w', encoding='utf-8') as out:
            json.dump({'id': checkpoint['id'], 'players': damaged}, out, separators=(',', ':'))
            out.flush()
            os.fsync(out.fileno())
        os.replace(name, evidence)
    finally:
        Path(name).unlink(missing_ok=True)
    return len(damaged)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--world', type=Path, default=Path('world'))
    args = parser.parse_args()
    try:
        count = check(args.world)
    except (OSError, ValueError, RecursionError):
        print('PumpTrace 玩家存档检查失败，请检查目录、权限和存档检查点。', file=sys.stderr)
        return 1
    print(f'PumpTrace 检测到 {count} 份截断的玩家存档。')
    return 0


if __name__ == '__main__':
    sys.exit(main())
