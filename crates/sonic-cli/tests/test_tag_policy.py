#!/usr/bin/env python3
"""Regression tests for credited-artist tagging in the batch runner."""
import importlib.util
import sys
import unittest
from pathlib import Path

SRC = Path(__file__).resolve().parents[1] / 'src'


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


batch = load('batch_tag_policy', SRC / 'ytm-artist-batch.py')
ytm = load('ytm_index_tag_policy', SRC / 'ytm_index.py')


class CreditedArtistTagTest(unittest.TestCase):
    def test_album_updates_leave_artist_to_sonic_core(self):
        updates = batch.album_updates('album', '2023', True)
        self.assertEqual(updates['RELEASE_TYPE'], 'ALBUM')
        self.assertEqual(updates['MUSICBRAINZ_ALBUMTYPE'], 'Album')
        self.assertEqual(updates['date'], '2023')
        self.assertEqual(updates['EXPLICIT'], '1')
        self.assertNotIn('artist', updates)
        self.assertNotIn('ALBUMARTIST', updates)

    def test_single_updates_leave_artist_to_sonic_core(self):
        updates = batch.single_updates('On the Radar Freestyle', True)
        self.assertEqual(updates['title'], 'On the Radar Freestyle')
        self.assertEqual(updates['RELEASE_TYPE'], 'SINGLE')
        self.assertEqual(updates['EXPLICIT'], '1')
        self.assertNotIn('artist', updates)
        self.assertNotIn('ALBUMARTIST', updates)

    def test_tag_flag_keeps_comma_separated_artist_value(self):
        self.assertEqual(
            batch.tag_flags({'artist': 'Drake, Central Cee'}),
            ['--tag=artist=Drake, Central Cee'])

    def test_performer_hints_are_hidden_flags_and_deduplicated(self):
        self.assertEqual(
            batch.performer_hint_flags(['Central Cee', 'central cee', 'Drake']),
            ['--performer-hint=Central Cee', '--performer-hint=Drake'])

    def test_ytm_credit_flags_are_deduplicated(self):
        self.assertEqual(
            batch.ytm_credit_flags(['Skeng', 'skeng', 'Jah Vinci']),
            ['--ytm-credit=Skeng', '--ytm-credit=Jah Vinci'])

    def test_credited_artists_for_track_splits_ampersands_and_merges_title_features(self):
        joined, parts = batch.credited_artists_for_track(
            'John Holt, The Wailers & Sly & Robbie',
            'Police in Helicopter (feat. Dennis Brown & Unknown)')
        self.assertEqual(
            joined, 'John Holt, The Wailers, Sly & Robbie, Dennis Brown')
        self.assertEqual(
            parts, ['John Holt', 'The Wailers', 'Sly & Robbie', 'Dennis Brown'])

    def test_ytm_column_extracts_linked_primary_and_featured_artists(self):
        col = {'musicResponsiveListItemFlexColumnRenderer': {'text': {'runs': [
            {'text': 'John Holt', 'navigationEndpoint': {'browseEndpoint': {'browseId': 'UC1'}}},
            {'text': ', '},
            {'text': 'The Wailers', 'navigationEndpoint': {'browseEndpoint': {'browseId': 'UC2'}}},
            {'text': ' & '},
            {'text': 'Sly & Robbie', 'navigationEndpoint': {'browseEndpoint': {'browseId': 'UC3'}}},
            {'text': ' • '},
            {'text': '1.2M plays'},
        ]}}}
        self.assertEqual(
            ytm._credited_artists_from_column(col),
            'John Holt, The Wailers, Sly & Robbie')

    def test_ytm_member_rows_capture_artist_and_skip_play_only_columns(self):
        data = {'items': [
            {'musicResponsiveListItemRenderer': {
                'playlistItemData': {'videoId': 'v1'},
                'flexColumns': [
                    {'musicResponsiveListItemFlexColumnRenderer': {'text': {'runs': [{'text': 'Track One'}]}}},
                    {'musicResponsiveListItemFlexColumnRenderer': {'text': {'runs': [
                        {'text': 'Central Cee', 'navigationEndpoint': {'browseEndpoint': {'browseId': 'UC1'}}},
                        {'text': ' & '},
                        {'text': 'J Hus', 'navigationEndpoint': {'browseEndpoint': {'browseId': 'UC2'}}},
                    ]}}},
                ],
            }},
            {'musicResponsiveListItemRenderer': {
                'playlistItemData': {'videoId': 'v2'},
                'flexColumns': [
                    {'musicResponsiveListItemFlexColumnRenderer': {'text': {'runs': [{'text': 'Track Two'}]}}},
                    {'musicResponsiveListItemFlexColumnRenderer': {'text': {'runs': [{'text': '450K plays'}]}}},
                ],
            }},
        ]}
        rows = ytm._member_rows(data)
        self.assertEqual(rows[0]['artist'], 'Central Cee, J Hus')
        self.assertNotIn('artist', rows[1])


if __name__ == '__main__':
    unittest.main()
