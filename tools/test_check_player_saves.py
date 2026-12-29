import gzip
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from uuid import UUID

SCRIPT = Path(__file__).resolve().with_name('check-player-saves.py')
SPEC = importlib.util.spec_from_file_location('check_player_saves', SCRIPT)
checker = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(checker)
ID = 'aaaabbbb-cccc-4ddd-8eee-ffffffffffff'


def player(i):
    return str(UUID(int=i))


class SaveCheck(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.world = self.root / 'world'
        self.saves = self.world / 'players' / 'data'
        self.saves.mkdir(parents=True)
        self.plugin = self.root / checker.DATA
        self.plugin.mkdir(parents=True)
        self.checkpoint = self.plugin / 'checkpoint.json'
        self.evidence = self.plugin / 'truncated.json'
        self.evidence.write_bytes(b'stale')
        self.now = 1_700_000_000_000_000_000

    def manifest(self, players):
        self.checkpoint.write_text(json.dumps({'id': ID, 'players': {p: {} for p in players}}))
        os.utime(self.checkpoint, ns=(self.now, self.now))

    def save(self, i, data, age=0):
        path = self.saves / (player(i) + '.dat')
        path.write_bytes(data)
        os.utime(path, ns=(self.now - age, self.now - age))
        return path

    def scan(self, *args, status=0):
        p = subprocess.run([sys.executable, '-B', SCRIPT, *args], cwd=self.root,
                           capture_output=True, text=True)
        self.assertEqual(p.returncode, status, p.stderr)
        self.assertNotIn(ID, p.stdout + p.stderr)
        self.assertNotIn(player(1), p.stdout + p.stderr)

    def test_only_recent_checkpoint_participants_with_truncation(self):
        self.manifest(map(player, range(1, 8)))
        original = self.checkpoint.read_bytes()
        compressed = gzip.compress(bytes(range(256)) * 4)
        self.save(1, b'')
        cut = self.save(2, compressed[:80], age=-1)
        self.save(3, compressed[:-1])
        self.save(4, compressed)
        self.save(5, compressed[:80], age=1)
        self.save(6, b'invalid')
        self.save(8, b'')
        custom = self.root / 'other'
        self.world.rename(custom)
        self.scan('--world', custom)
        self.assertEqual(json.loads(self.evidence.read_text()),
                         {'id': ID, 'players': [player(i) for i in (1, 2, 3)]})
        self.assertEqual(self.checkpoint.read_bytes(), original)
        self.assertEqual((custom / cut.relative_to(self.world)).read_bytes(), compressed[:80])
        self.scan()
        self.assertFalse(self.evidence.exists())

    def test_invalid_crc_malformed_and_complete_members_are_not_truncation(self):
        data = gzip.compress(b'data')
        wrong = data[:-8] + bytes([data[-8] ^ 1]) + data[-7:]
        for sample in [data, data + data[:-1], wrong, wrong[:-6], data[:9], data[:10] + b'\x07']:
            self.assertFalse(checker.truncated(sample))
        self.assertTrue(checker.truncated(data[:-8]))
        with patch.object(checker, 'MAX_BYTES', 128):
            self.assertFalse(checker.truncated(gzip.compress(b'x' * 129)[:-1]))

    def test_checkpoint_cut_during_dynamic_deflate_table(self):
        # A Release Pumpkin player file cut before DEFLATE emits the first NBT byte.
        cut = bytes.fromhex('1f8b08000000000000ff85563d8c1b45147e7b7b766c5f2e39c80502241020')
        self.manifest([player(1), player(2), player(3)])
        self.save(1, cut)
        self.save(2, cut[:10] + b'\xff' * 21)
        self.save(3, cut, age=1)
        self.scan()
        self.assertEqual(json.loads(self.evidence.read_text())['players'], [player(1)])

    def test_size_limit_and_symlinks(self):
        self.manifest([player(1), player(2), player(3)])
        target = self.save(4, b'')
        (self.saves / (player(1) + '.dat')).symlink_to(target)
        with self.save(2, b'').open('ab') as large:
            large.truncate(checker.MAX_BYTES + 1)
        self.save(3, b'', age=1)
        self.evidence.unlink()
        self.evidence.symlink_to(self.checkpoint)
        self.scan()
        self.assertFalse(self.evidence.is_symlink())
        self.assertFalse(self.evidence.exists())
        linked = self.root / 'linked'
        linked.symlink_to(self.world, target_is_directory=True)
        self.scan('--world', linked, status=1)
        self.assertTrue(self.checkpoint.is_file())
        self.checkpoint.unlink()
        self.checkpoint.symlink_to(target)
        self.scan(status=1)
        self.assertTrue(self.checkpoint.is_symlink())

    def test_stale_evidence_is_removed_even_for_unusable_checkpoints(self):
        self.scan()
        self.assertFalse(self.evidence.exists())
        for names in [[ID.upper()], ['../path'], list(map(player, range(65)))]:
            self.manifest(names)
            self.evidence.write_bytes(b'stale')
            self.scan(status=1)
            self.assertFalse(self.evidence.exists())
            self.assertTrue(self.checkpoint.exists())
        with self.checkpoint.open('wb') as f:
            f.truncate(checker.MAX_BYTES + 1)
        self.scan(status=1)

    def test_publish_error_does_not_leave_partial_evidence(self):
        self.manifest([player(1)])
        self.save(1, b'')
        with patch.object(checker, 'DATA', self.plugin), patch.object(os, 'replace', side_effect=OSError):
            with self.assertRaises(OSError):
                checker.check(self.world)
        self.assertEqual(list(self.plugin.iterdir()), [self.checkpoint])


if __name__ == '__main__':
    unittest.main()
