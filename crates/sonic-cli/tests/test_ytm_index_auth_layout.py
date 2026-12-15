#!/usr/bin/env python3
"""Regression tests for signed-out YTM responses and stale index detection.

YouTube returns release tiles with `watchPlaylistEndpoint` when the request is
effectively signed out. That still carries the exact OLAK5uy_ playlist id, so the
index must accept it instead of leaving every album unresolved. The index also
has to tell the user when its cookie-derived metadata is incomplete.

Run with: python3 -m unittest discover -s crates/sonic-cli/tests -v
"""
import importlib.util
import io
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import ExitStack
from pathlib import Path
from unittest import mock

SRC = Path(__file__).resolve().parents[1] / 'src'
sys.path.insert(0, str(SRC))


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


ytm = load('ytm_index_auth_layout', SRC / 'ytm_index.py')
batch = load('batch_auth_layout', SRC / 'ytm-artist-batch.py')


def tile(title, playlist_id, *, signed_out=False, browse_id='MPREbTEST',
         video_id='video-test'):
    watch = ({'watchPlaylistEndpoint': {'playlistId': playlist_id}}
             if signed_out else
             {'watchEndpoint': {'videoId': video_id,
                                'playlistId': playlist_id}})
    return {'musicTwoRowItemRenderer': {
        'title': {'runs': [{'text': title}]},
        'subtitle': {'runs': [{'text': 'Album • 2020'}]},
        'navigationEndpoint': {'browseEndpoint': {
            'browseId': browse_id,
            'params': 'params',
            'browseEndpointContextSupportedConfigs': {
                'browseEndpointContextMusicConfig': {
                    'pageType': 'MUSIC_PAGE_TYPE_ALBUM',
                },
            },
        }},
        'thumbnailOverlay': {'musicItemThumbnailOverlayRenderer': {'content': {
            'musicPlayButtonRenderer': {'playNavigationEndpoint': watch},
        }}},
    }}


class SignedOutLayoutTest(unittest.TestCase):
    def test_watch_endpoint_accepts_signed_out_playlist_layout(self):
        item = tile('Anonymous Album', 'OLAK5uyANON', signed_out=True)
        self.assertEqual(ytm._watch_endpoint(item['musicTwoRowItemRenderer']),
                         {'playlistId': 'OLAK5uyANON'})

    def test_build_keeps_playlist_id_from_signed_out_tiles(self):
        artist_page = {'contents': [
            tile('Anonymous Album', 'OLAK5uyANON', signed_out=True),
        ]}
        notes = []

        def fake_api(endpoint, extra, **_kwargs):
            self.assertEqual(endpoint, 'browse')
            if extra.get('browseId') == 'UCARTIST':
                return artist_page
            return {}

        with mock.patch.object(ytm, 'api', side_effect=fake_api), \
                mock.patch.object(ytm, 'artist_browse_id',
                                  return_value=('UCARTIST', 'Test Artist')):
            index = ytm.build('test artist', note=notes.append)

        release = index['albums']['anonymous album']
        self.assertEqual(release['playlistId'], 'OLAK5uyANON')
        self.assertIsNone(release['videoId'])
        self.assertTrue(any('signed-out' in note and 'cookies' in note
                            for note in notes), notes)

    def test_release_id_warning_calls_out_missing_playlists(self):
        warning = ytm.release_id_warning({'albums': {
            'one': {'title': 'One', 'browseId': 'MPREb1'},
        }})
        self.assertIn('no playlist ID', warning)
        self.assertIn('--refresh-index', warning)

    def test_release_id_warning_calls_out_signed_out_metadata(self):
        warning = ytm.release_id_warning({'albums': {
            'one': {'title': 'One', 'playlistId': 'OLAK5uy1'},
        }})
        self.assertIn('signed-out', warning)
        self.assertIn('cookies', warning)

    def test_complete_index_has_no_warning(self):
        self.assertIsNone(ytm.release_id_warning({'albums': {
            'one': {'title': 'One', 'playlistId': 'OLAK5uy1',
                    'videoId': 'video1'},
        }}))

    def test_missing_playlist_keys_only_flags_recoverable_releases(self):
        index = {'albums': {
            'missing': {'browseId': 'MPREb1'},
            'complete': {'browseId': 'MPREb2', 'playlistId': 'OLAK5uy2'},
            'no-browse': {},
        }}
        self.assertEqual(ytm.missing_playlist_keys(index), ['missing'])


class CachedIndexRecoveryTest(unittest.TestCase):
    def test_index_album_recovers_playlist_from_release_browse_id(self):
        index = {
            'artistName': 'Anita Baker',
            'albums': {
                'rapture': {'title': 'Rapture', 'year': '2007',
                            'browseId': 'MPREbRAPTURE'},
            },
        }
        release = {
            'playlist': 'OLAK5uyRAPTURE',
            'titles': ['Sweet Love', 'Caught Up in the Rapture'],
            'video_ids': ['video-sweet-love'],
        }
        with mock.patch.object(batch.ytm_index, 'album_playlist',
                               return_value=release):
            info = batch.index_album(index, None, 'Anita Baker',
                                     'Rapture', '2007')

        self.assertEqual(info['playlist_id'], 'OLAK5uyRAPTURE')
        self.assertEqual(info['titles'], release['titles'])
        self.assertEqual(info['tracks'], 2)
        self.assertEqual(index['albums']['rapture']['playlistId'],
                         'OLAK5uyRAPTURE')
        self.assertEqual(index['albums']['rapture']['videoId'],
                         'video-sweet-love')

    def test_index_album_returns_none_when_release_lookup_fails(self):
        index = {'albums': {
            'rapture': {'title': 'Rapture', 'browseId': 'MPREbRAPTURE'},
        }}
        for error in (batch.ytm_index.YtmError('offline'),
                      FileNotFoundError('cookies.txt')):
            with self.subTest(error=type(error).__name__), \
                    mock.patch.object(batch.ytm_index, 'album_playlist',
                                      side_effect=error):
                self.assertIsNone(batch.index_album(
                    index, None, 'Anita Baker', 'Rapture', '2007'))


class CookieAndErrorHandlingTest(unittest.TestCase):
    def test_load_cookies_parses_httponly_and_skips_expired(self):
        future = int(time.time()) + 3600
        past = int(time.time()) - 3600
        with tempfile.TemporaryDirectory() as tmp:
            cookie_file = Path(tmp) / 'cookies.txt'
            cookie_file.write_text(
                '# Netscape HTTP Cookie File\n'
                f'.youtube.com\tTRUE\t/\tTRUE\t{future}\tSAPISID\tok\n'
                f'#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\tHSID\tsession\n'
                f'.youtube.com\tTRUE\t/\tTRUE\t{past}\tOLD\tstale\n',
                encoding='utf-8',
            )
            cookies = ytm.load_cookies(cookie_file)
        self.assertEqual(cookies, {'SAPISID': 'ok', 'HSID': 'session'})

    def test_load_cookies_raises_ytm_error_when_missing(self):
        with self.assertRaises(ytm.YtmError):
            ytm.load_cookies('/tmp/definitely-missing-ytm-cookies-file.txt')

    def test_require_authenticated_cookies_detects_expired_sapisid(self):
        past = int(time.time()) - 60
        with tempfile.TemporaryDirectory() as tmp:
            cookie_file = Path(tmp) / 'cookies.txt'
            cookie_file.write_text(
                f'.youtube.com\tTRUE\t/\tTRUE\t{past}\tSAPISID\tstale\n',
                encoding='utf-8',
            )
            with self.assertRaises(ytm.YtmError) as ctx:
                ytm.require_authenticated_cookies(cookie_file)
        self.assertIn('expired', str(ctx.exception))

    def test_api_retries_invalid_json_and_raises_ytm_error(self):
        bad_resp = mock.MagicMock()
        bad_resp.__enter__.return_value = bad_resp
        bad_resp.read.return_value = b'<html>rate limited</html>'
        with mock.patch.object(ytm.urllib.request, 'urlopen',
                               return_value=bad_resp) as urlopen, \
                mock.patch.object(ytm.time, 'sleep'):
            with self.assertRaises(ytm.YtmError):
                ytm.api('browse', {'browseId': 'UC1'}, cookies={}, retries=1)
        self.assertEqual(urlopen.call_count, 2)
        req = urlopen.call_args[0][0]
        self.assertNotIn('Authorization', req.headers)
        self.assertNotIn('X-youtube-bootstrap-logged-in',
                         {k.lower(): v for k, v in req.headers.items()})

    def test_member_refresh_error_note_works_with_one_arg_callback(self):
        index = {
            'albums': {'one': {'title': 'One', 'browseId': 'MPREb1'}},
            'members': {'one': [{'videoId': 'v1', 'title': 'Song 1'}]},
        }
        notes = []
        with mock.patch.object(ytm, 'api', side_effect=ytm.YtmError('boom')):
            ytm.refresh_release_members(index, ['one'], note=notes.append)
            index['members'].pop('one')
            ytm.fetch_release_members(index, ['one'], note=notes.append)
        self.assertEqual(len(notes), 2)
        self.assertTrue(all('could not refresh member tracks' in n for n in notes))

    def test_flat_dedupe_log_uses_release_key_for_in_run_owner(self):
        index = {
            'artist': 'Test Artist',
            'artistName': 'Test Artist',
            'albums': {
                'early': {'title': 'Early', 'year': '2020', 'type': 'album',
                          'playlistId': 'OLAK5uyEARLY', 'videoId': 'v1'},
                'later': {'title': 'Later', 'year': '2021', 'type': 'album',
                          'playlistId': 'OLAK5uyLATER', 'videoId': 'v2'},
            },
            'members': {
                'early': [{'videoId': 'v1', 'title': 'Track One'}],
                'later': [{'videoId': 'v1', 'title': 'Track One'},
                          {'videoId': 'v2', 'title': 'Track Two'}],
            },
            'trackOwners': {},
            'excludedMembers': {},
            'flatDedupe': True,
            'tracks': {},
            'videos': {},
        }
        from types import SimpleNamespace
        messages = []

        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            argv = [
                'get-catalog', '--artist', 'Test Artist',
                '--root', str(base / 'lib'),
                '--state', str(base / 'state.json'),
                '--config-dir', str(base / 'cfg'),
                '--cli', '/bin/true', '--ytdlp', '/bin/true',
                '--album-concurrency', '1',
                '--selected-albums',
                '[["2020", "Early", ""], ["2021", "Later", ""]]',
                '--selected-singles', '[]',
            ]
            with ExitStack() as stack:
                stack.enter_context(mock.patch.object(sys, 'argv', argv))
                stack.enter_context(mock.patch.object(
                    batch, 'log', lambda m='', *a, **k: messages.append(str(m))))
                stack.enter_context(mock.patch.object(
                    batch, 'install_signal_handlers', lambda *a, **k: None))
                stack.enter_context(mock.patch.object(
                    batch, 'PROGRESS', mock.MagicMock()))
                stack.enter_context(mock.patch.object(
                    batch.ytm_index, 'load', return_value=index))
                stack.enter_context(mock.patch.object(
                    batch, 'find_existing_album', return_value=None))
                stack.enter_context(mock.patch.object(
                    batch, 'playlist_sizes', return_value=[100]))
                stack.enter_context(mock.patch.object(
                    batch, 'download',
                    return_value=SimpleNamespace(returncode=1, stdout='', stderr='')))
                batch.main()

        dedupe_logs = [m for m in messages if 'flat dedupe: skip' in m]
        self.assertTrue(dedupe_logs, messages)
        self.assertFalse(any('not selected in this run' in m for m in dedupe_logs),
                         dedupe_logs)

    def test_single_download_failure_records_failed_state(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            state_path = base / 'state.json'
            argv = [
                'get-catalog', '--artist', 'Test Artist',
                '--songs', 'One Song',
                '--no-artist-index',
                '--root', str(base / 'lib'),
                '--state', str(state_path),
                '--config-dir', str(base / 'cfg'),
                '--cli', '/bin/true', '--ytdlp', '/bin/true',
            ]
            messages = []
            with ExitStack() as stack:
                stack.enter_context(mock.patch.object(sys, 'argv', argv))
                stack.enter_context(mock.patch.object(
                    batch, 'log', lambda m='', *a, **k: messages.append(str(m))))
                stack.enter_context(mock.patch.object(
                    batch, 'install_signal_handlers', lambda *a, **k: None))
                stack.enter_context(mock.patch.object(
                    batch, 'PROGRESS', mock.MagicMock()))
                stack.enter_context(mock.patch.object(
                    batch, 'resolve_single',
                    return_value=('https://music.youtube.com/watch?v=v1',
                                  {'artist': 'Test Artist'})))
                stack.enter_context(mock.patch.object(
                    batch, 'download',
                    side_effect=subprocess.TimeoutExpired('cmd', 600)))
                batch.main()
            saved = batch.load_state(state_path)
            self.assertEqual(saved['singles']['One Song']['status'], 'failed')
            self.assertIn('timeout', saved['singles']['One Song']['error'])


if __name__ == '__main__':
    unittest.main()
