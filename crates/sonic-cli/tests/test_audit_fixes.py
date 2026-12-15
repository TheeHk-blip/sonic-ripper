#!/usr/bin/env python3
"""Regression tests for fixes discovered during the codebase audit."""
import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

SRC = Path(__file__).resolve().parents[1] / 'src'


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


sys.path.insert(0, str(SRC))
opus_retag = load('opus_retag_audit', SRC / 'opus_retag.py')
opus_settags = load('opus_settags_audit', SRC / 'opus_settags.py')
batch = load('batch_audit', SRC / 'ytm-artist-batch.py')
ytm_idx = load('ytm_index_audit', SRC / 'ytm_index.py')


def build_minimal_opus():
    head_payload = b'OpusHead\x01\x02\x00\x00\x80\xbb\x00\x00\x00\x00\x00'
    head_page = opus_retag.build_page(2, 0, 1234, 0, [len(head_payload)], head_payload)

    vendor = b'sonic'
    comment = b'title=Test'
    tags_payload = (
        b'OpusTags'
        + len(vendor).to_bytes(4, 'little')
        + vendor
        + (1).to_bytes(4, 'little')
        + len(comment).to_bytes(4, 'little')
        + comment
    )
    tags_page = opus_retag.build_page(0, 0, 1234, 1, [len(tags_payload)], tags_payload)

    audio_payload = b'\xf8\xff\xfe'
    audio_page = opus_retag.build_page(4, 960, 1234, 2, [len(audio_payload)], audio_payload)
    return head_page + tags_page + audio_page


class AuditFixesTest(unittest.TestCase):
    def test_opus_settags_updates_valid_opus_stream(self):
        raw = build_minimal_opus()
        patched = opus_settags.set_tags(raw, {'artist': 'Buju Banton', 'date': '1995'})
        comments = opus_settags.read_comments(patched)
        self.assertIn('artist=Buju Banton', comments)
        self.assertIn('date=1995', comments)
        self.assertIn('title=Test', comments)

    def test_batch_tag_fields_includes_artist_and_single_paren_variant(self):
        self.assertIn('artist', batch.TAG_FIELDS)
        idx = {
            'videos': {
                'v1': {'title': 'Song', 'explicit': True},
                'v2': {'title': 'Song', 'explicit': False},
            }
        }
        self.assertEqual(batch.explicit_variant(idx, 'Song', True), 'Explicit')
        self.assertEqual(batch.explicit_variant(idx, 'Song', False), 'Clean')

    def test_non_ascii_slug_and_normkey_do_not_collapse(self):
        self.assertNotEqual(batch.slug('宇多田ヒカル'), '')
        self.assertNotEqual(batch.slug('宇多田ヒカル'), batch.slug('Анна'))
        self.assertNotEqual(ytm_idx.normkey('宇多田ヒカル'), '')

    def test_run_with_monitor_drains_large_pipe_output(self):
        class FakeMonitor:
            SAMPLE_INTERVAL = 0.05

            def register(self, pid, tmp_root=None):
                pass

            def sample(self):
                return 0

            def file_sizes(self):
                return []

        with tempfile.TemporaryDirectory() as tmp:
            batch.RUN_CONTEXT.tmp_dir = Path(tmp)
            try:
                p = batch.run(
                    [sys.executable, '-c', 'import sys; sys.stdout.write("A" * 200000); sys.stderr.write("B" * 200000)'],
                    timeout=10,
                    monitor=FakeMonitor(),
                )
            finally:
                batch.RUN_CONTEXT.tmp_dir = None
            self.assertEqual(p.returncode, 0)
            self.assertEqual(len(p.stdout), 200000)
            self.assertEqual(len(p.stderr), 200000)


if __name__ == '__main__':
    unittest.main()
