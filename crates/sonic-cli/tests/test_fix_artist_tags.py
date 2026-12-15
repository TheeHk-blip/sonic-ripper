#!/usr/bin/env python3
"""Tests for fix_artist_tags.py (tag cleaning, index refresh, cost guards)."""
import importlib.util
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SRC = Path(__file__).resolve().parents[1] / 'src'


def load(name, path):
    if str(SRC) not in sys.path:
        sys.path.insert(0, str(SRC))
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


fixer = load('fix_artist_tags', SRC / 'fix_artist_tags.py')


class PerformerCreditsParityTest(unittest.TestCase):
    def test_drops_aliases_writers_producers_and_non_topic_handles(self):
        info = {
            'artists': [
                'Buju Banton', 'Capleton', 'Richie Spice',
                'Mark Myrie', 'Richell Bonner', 'Anthony St Aubyn Kelly',
            ],
            'channel': 'BujuBantonOfficial',
            'uploader': 'BujuBantonOfficial',
            'description': 'Producer: Mr. G\nMusic Publisher: Greensleeves',
        }
        self.assertEqual(
            fixer.performer_credits_from_info(info, ['Buju Banton'], 'Baba Boom Riddim'),
            'Buju Banton',
        )

    def test_keeps_associated_performer_feat_and_drops_channel_alias(self):
        info = {
            'artists': ['Childish Gambino', 'Jorja Smith', 'Amaarae'],
            'channel': 'Donald Glover',
            'uploader': 'Donald Glover',
            'description': (
                'Associated Performer: Childish Gambino feat. Jorja Smith & Amaarae\n'
                'Executive Producer, Composer, Lyricist, Producer: Donald Glover'
            ),
        }
        self.assertEqual(
            fixer.performer_credits_from_info(info, [], 'In The Night'),
            'Childish Gambino, Jorja Smith, Amaarae',
        )

    def test_local_cleanup_strips_noise_without_network(self):
        cleaned = fixer.clean_local_artist_tag(
            'Don Carlos, CARLOS, DON, Arr: PALMER, ROBERT, A. Graham, Unknown',
            title='Prophecy (feat. Gold)',
            primary_artist='Don Carlos',
        )
        self.assertEqual(cleaned, 'Don Carlos, Gold')


class FixArtistFolderTest(unittest.TestCase):
    def test_refreshes_ytm_index_before_fixing_and_skips_clean_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            artist_dir = tmp_path / 'Buju Banton'
            album_dir = artist_dir / '2024 - Album'
            singles_dir = artist_dir / 'SINGLES'
            album_dir.mkdir(parents=True)
            singles_dir.mkdir(parents=True)
            t1 = album_dir / '01 - Track One.opus'
            t2 = album_dir / '02 - Track Two.opus'
            s1 = singles_dir / 'Buju Banton - Solo.opus'
            for f in (t1, t2, s1):
                f.write_bytes(b'OggS')

            state_dir = tmp_path / 'state'
            state_dir.mkdir()
            (state_dir / 'buju-banton.json').write_text(json.dumps({
                'root': str(artist_dir),
                'albums': {'Album': {'folder': '2024 - Album', 'release_key': 'album'}},
                'singles': {'Solo': {'url': 'https://music.youtube.com/watch?v=v-solo'}},
            }))
            (state_dir / 'buju-banton-ytm-index.json').write_text(json.dumps({
                'artist': 'Buju Banton',
                'artistName': 'Buju Banton',
                'channelBrowseId': 'UC1234567890123456789012',
                'albums': {'album': {'title': 'Album', 'browseId': 'MPREb1'}},
                'tracks': {},
                'videos': {},
                'members': {},
            }))

            fresh_index = {
                'artist': 'Buju Banton',
                'artistName': 'Buju Banton',
                'channelBrowseId': 'UC1234567890123456789012',
                'albums': {'album': {'title': 'Album', 'browseId': 'MPREb1'}},
                'tracks': {'solo': {'videoId': 'v-solo', 'title': 'Solo', 'artist': 'Buju Banton'}},
                'videos': {'v-solo': {'videoId': 'v-solo', 'title': 'Solo', 'artist': 'Buju Banton'}},
                'members': {
                    'album': [
                        {'videoId': 'v1', 'title': 'Track One', 'artist': 'Buju Banton, Capleton'},
                        {'videoId': 'v2', 'title': 'Track Two', 'artist': 'Buju Banton'},
                    ]
                },
            }

            tags_by_path = {
                t1: {'title': 'Track One', 'artist': 'Buju Banton, Capleton, Mark Myrie', 'album': 'Album'},
                t2: {'title': 'Track Two', 'artist': 'Buju Banton', 'album': 'Album'},
                s1: {'title': 'Solo', 'artist': 'Buju Banton, A. Writer', 'album': ''},
            }
            retags = []

            def fake_probe(path):
                return path, tags_by_path[path], None

            def fake_retag(cli, path, new_artist, config_dir=None):
                retags.append((path, new_artist))
                return path, True, None

            with mock.patch.object(fixer, 'probe_file', side_effect=fake_probe), \
                    mock.patch.object(fixer, 'retag_one', side_effect=fake_retag), \
                    mock.patch.object(fixer.ytm_index, 'require_authenticated_cookies'), \
                    mock.patch.object(fixer.ytm_index, 'build', return_value=fresh_index) as m_build, \
                    mock.patch.object(fixer.ytm_index, 'refresh_release_members') as m_refresh, \
                    mock.patch.object(fixer.ytm_index, 'save'):
                summary = fixer.fix_artist_folder(
                    artist_dir,
                    state_dir=state_dir,
                    cache_dirs=[],
                    workers=2,
                    log=lambda *_a, **_k: None,
                )

            m_build.assert_called_once_with(
                'Buju Banton', note=mock.ANY, channel='UC1234567890123456789012')
            m_refresh.assert_called_once_with(fresh_index, ['album'], note=mock.ANY)
            self.assertEqual(summary['updated'], 2)
            self.assertEqual(summary['unchanged'], 1)
            self.assertEqual(
                sorted((p.name, a) for p, a in retags),
                [
                    ('01 - Track One.opus', 'Buju Banton, Capleton'),
                    ('Buju Banton - Solo.opus', 'Buju Banton'),
                ],
            )

    def test_avoids_ytm_refresh_when_more_expensive_than_redownloading(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            artist_dir = tmp_path / 'Artist'
            (artist_dir / '2020 - Alb0').mkdir(parents=True)
            track = artist_dir / '2020 - Alb0' / '01 - Song.opus'
            track.write_bytes(b'OggS')

            logs = []
            with mock.patch.object(fixer, 'REDOWNLOAD_SECS_PER_TRACK', 5.0), \
                    mock.patch.object(fixer, 'probe_file',
                                      return_value=(track, {'title': 'Song', 'artist': 'Artist, A. Writer'}, None)), \
                    mock.patch.object(fixer, 'retag_one', return_value=(track, True, None)) as m_retag, \
                    mock.patch.object(fixer.ytm_index, 'require_authenticated_cookies'), \
                    mock.patch.object(fixer.ytm_index, 'build') as m_build:
                summary = fixer.fix_artist_folder(
                    artist_dir,
                    state_dir=tmp_path / 'state',
                    cache_dirs=[],
                    workers=1,
                    log=logs.append,
                )

            m_build.assert_not_called()
            self.assertTrue(any('avoiding YTM index refresh' in line for line in logs))
            m_retag.assert_called_once_with(mock.ANY, track, 'Artist', None)
            self.assertEqual(summary['updated'], 1)

    def test_dry_run_makes_no_retag_calls(self):
        with tempfile.TemporaryDirectory() as tmp:
            artist_dir = Path(tmp) / 'Artist'
            artist_dir.mkdir()
            track = artist_dir / '01 - Song.opus'
            track.write_bytes(b'OggS')

            with mock.patch.object(fixer, 'probe_file',
                                   return_value=(track, {'title': 'Song', 'artist': 'Artist, Unknown'}, None)), \
                    mock.patch.object(fixer, 'retag_one') as m_retag:
                summary = fixer.fix_artist_folder(
                    artist_dir,
                    dry_run=True,
                    offline=True,
                    state_dir=Path(tmp) / 'state',
                    cache_dirs=[],
                    log=lambda *_a, **_k: None,
                )

            m_retag.assert_not_called()
            self.assertEqual(summary['updated'], 0)
            self.assertEqual(len(summary['jobs']), 1)

    def test_preserves_featured_artist_from_ytm_member_title_when_file_title_stripped(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            artist_dir = tmp_path / 'Shenseea'
            album_dir = artist_dir / '2022 - ALPHA'
            album_dir.mkdir(parents=True)
            t1 = album_dir / '01 - Target.opus'
            t1.write_bytes(b'OggS')

            state_dir = tmp_path / 'state'
            state_dir.mkdir()
            (state_dir / 'shenseea.json').write_text(json.dumps({
                'root': str(artist_dir),
                'albums': {'ALPHA': {'folder': '2022 - ALPHA', 'release_key': 'alpha'}},
            }))
            (state_dir / 'shenseea-ytm-index.json').write_text(json.dumps({
                'artist': 'Shenseea',
                'artistName': 'Shenseea',
                'albums': {'alpha': {'title': 'ALPHA', 'browseId': 'MPREb1'}},
                'tracks': {},
                'videos': {},
                'members': {
                    'alpha': [
                        {'videoId': '-1Xm5ykfIuA', 'title': 'Target (feat. Tyga)', 'artist': 'Shenseea'},
                    ],
                },
            }))

            with mock.patch.object(fixer, 'probe_file',
                                   return_value=(t1, {'title': 'Target', 'artist': 'Shenseea, Tyga', 'album': 'ALPHA'}, None)), \
                    mock.patch.object(fixer, 'retag_one') as m_retag:
                summary = fixer.fix_artist_folder(
                    artist_dir,
                    offline=True,
                    state_dir=state_dir,
                    cache_dirs=[],
                    log=lambda *_a, **_k: None,
                )

            m_retag.assert_not_called()
            self.assertEqual(summary['unchanged'], 1)
            self.assertEqual(summary['updated'], 0)

    def test_filters_producer_from_ytm_artists_when_yt_info_confirms_role(self):
        info = {
            'description': 'Producer: Di Genius\nStudio Producer: Droptop Records\nComposer: Masicka',
        }
        self.assertEqual(
            fixer.filter_ytm_artists_with_info(
                'Shenseea, Masicka, Di Genius, Droptop', info, ['Shenseea'], 'Hit & Run'),
            'Shenseea, Masicka',
        )

    def test_does_not_inject_unverified_ytm_producers_or_mismatch_remixes(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            artist_dir = tmp_path / 'Skeng'
            singles_dir = artist_dir / 'SINGLES'
            singles_dir.mkdir(parents=True)
            vibes = singles_dir / 'Skeng - Vibes.opus'
            seh_feh = singles_dir / 'Skeng, Jah Vinci - Seh Feh.opus'
            rain = singles_dir / 'SKENG - Rain Like Hail.opus'
            hasta = singles_dir / 'Skeng - Hasta Lavista.opus'
            remix = singles_dir / 'Likkle Miss (THE FINE NINE Remix).opus'
            for f in (vibes, seh_feh, rain, hasta, remix):
                f.write_bytes(b'OggS')

            state_dir = tmp_path / 'state'
            state_dir.mkdir()
            (state_dir / 'skeng-ytm-index.json').write_text(json.dumps({
                'artist': 'Skeng',
                'artistName': 'Skeng',
                'albums': {},
                'tracks': {
                    'likkle miss': {'videoId': 'v-orig', 'title': 'Likkle Miss', 'artist': 'Skeng, Droptop'},
                    'vibes': {'videoId': 'v-vibes', 'title': 'Vibes', 'artist': 'Skeng, Droptop'},
                    'seh feh': {'videoId': 'v-seh', 'title': 'Seh Feh', 'artist': 'Skeng, Jah Vinci, Notnice'},
                    'rain like hail': {'videoId': 'v-rain', 'title': 'Rain Like Hail', 'artist': 'SKENG'},
                    'hasta lavista': {'videoId': 'v-hasta', 'title': 'Hasta Lavista', 'artist': 'Skeng'},
                },
                'videos': {
                    'v-orig': {'videoId': 'v-orig', 'title': 'Likkle Miss', 'artist': 'Skeng, Droptop'},
                    'v-vibes': {'videoId': 'v-vibes', 'title': 'Vibes', 'artist': 'Skeng, Droptop'},
                    'v-seh': {'videoId': 'v-seh', 'title': 'Seh Feh', 'artist': 'Skeng, Jah Vinci, Notnice'},
                    'v-rain': {'videoId': 'v-rain', 'title': 'Rain Like Hail', 'artist': 'SKENG'},
                    'v-hasta': {'videoId': 'v-hasta', 'title': 'Hasta Lavista', 'artist': 'Skeng'},
                },
                'members': {},
            }))

            tags_by_path = {
                vibes: {'title': 'Vibes', 'artist': 'Skeng'},
                seh_feh: {'title': 'Seh Feh', 'artist': 'Skeng, Jah Vinci'},
                rain: {'title': 'Rain Like Hail', 'artist': 'Skeng'},
                hasta: {'title': 'Hasta Lavista', 'artist': 'Skeng, Shane O'},
                remix: {
                    'title': 'Likkle Miss (THE FINE NINE Remix)',
                    'artist': 'Nicki Minaj, Skeng, Spice',
                },
            }

            with mock.patch.object(fixer, 'probe_file', side_effect=lambda p: (p, tags_by_path[p], None)), \
                    mock.patch.object(fixer, 'retag_one') as m_retag:
                summary = fixer.fix_artist_folder(
                    artist_dir,
                    offline=True,
                    state_dir=state_dir,
                    cache_dirs=[],
                    log=lambda *_a, **_k: None,
                )

            m_retag.assert_not_called()
            self.assertEqual(summary['unchanged'], 5)
            self.assertEqual(summary['updated'], 0)


if __name__ == '__main__':
    unittest.main()
