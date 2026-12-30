import importlib.util
import pathlib
import unittest

spec = importlib.util.spec_from_file_location('selector',pathlib.Path(__file__).with_name('text-target.py'))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

def row(text, x, y, line=1, conf=95, w=35, h=20):
    return dict(level='5', text=text, conf=str(conf),left=str(x),top=str(y),width=str(w),height=str(h),
                page_num='1',block_num='1',par_num='1',line_num=str(line))

class Selector(unittest.TestCase):
    def test_phrase_not_exact_line(self):
        rows=[row('Home',55,100),row('other',95,100)]
        self.assertEqual(m.find(rows,m.words('Home'),True,400,960),[])
        self.assertEqual(m.find(rows,m.words('Home'),False,400,960),[(72,110)])
    def test_paired_sidebar_unique(self):
        rows=[row('Home',55,100),row('Other',100,100),row('Settings',55,600,2,w=70)]
        self.assertEqual(m.nav_points(rows,400,960),{'Home':(72,110),'Settings':(90,610)})
    def test_ambiguous_rejected(self):
        rows=[row('Home',55,100),row('Settings',55,600,2),row('Home',55,340,3)]
        with self.assertRaises(ValueError): m.nav_points(rows,400,960)
    def test_missing_other_label_rejected(self):
        self.assertIsNone(m.nav_points([row('Home',55,100)],400,960))
    def test_horizontal_alignment_required(self):
        self.assertIsNone(m.nav_points([row('Home',55,100),row('Settings',250,600,2)],400,960))
    def test_vertical_separation_required(self):
        self.assertIsNone(m.nav_points([row('Home',55,100),row('Settings',70,110,2)],400,960))
    def test_unreliable_and_outside_crop(self):
        rows=[row('Home',395,100),row('Home',55,100,2,conf=12),row('Home',-5,52,3)]
        self.assertEqual(m.find(rows,m.words('Home'),False,400,960),[])
    def test_body_multiword_phrase(self):
        rows=[row('Add',550,400),row('an',590,400,w=20),row('addon',620,400,w=45),row('!',670,400)]
        self.assertEqual(m.find(rows,m.words('Add an addon'),False,1600,960),[(607,410)])

class SettingsRoute(unittest.TestCase):
    def test_confirmed_981_client(self):
        # Actual observed center at (96,575), independent of Home OCR.
        rows=[row('Settings',64,565,w=64,h=20)]
        self.assertEqual(m.settings_row(rows,192,981),(96,575))
    def test_other_view_height(self):
        self.assertEqual(m.settings_row([row('Settings',64,474,w=64,h=20)],192,800),(96,484))
    def test_settings_word_outside_expected_row(self):
        with self.assertRaises(ValueError):
            m.settings_row([row('Settings',64,70,w=64)],192,981)
    def test_duplicate_rejected_even_with_correct_expected_row(self):
        with self.assertRaises(ValueError):
            m.settings_row([row('Settings',64,565,w=64),row('Settings',64,300,2,w=64)],192,981)
    def test_outside_crop(self):
        self.assertIsNone(m.settings_row([row('Settings',596,60,w=64)],192,981))
    def test_wrong_crop_rejected(self):
        with self.assertRaises(ValueError):
            m.settings_row([row('Settings',64,565,w=64)],400,981)
    def test_incomplete_or_generic_text_not_target(self):
        self.assertIsNone(m.settings_row([row('Setting',64,565,w=64)],192,981))
    def test_weak_confidence_not_target(self):
        self.assertIsNone(m.settings_row([row('Settings',64,565,conf=12,w=64)],192,981))
    def test_diagnostics_only_no_targeting_expansion(self):
        self.assertIn('Something went wrong',m.DIAGNOSTIC_LABELS)
        self.assertNotIn('Something went wrong',m.LABELS)

class YouCategory(unittest.TestCase):
    def test_confirmed_look_to_you_category(self):
        rows=[row('Settings',136,129,w=72),row('You',132,210,2,w=40)]
        self.assertEqual(m.settings_category(rows,400,981),(152,220))
    def test_requires_actual_settings_header(self):
        self.assertIsNone(m.settings_category([row('You',132,210,w=40)],400,981))
    def test_duplicate_you_rejected(self):
        rows=[row('Settings',136,129,w=72),row('You',132,210,2,w=40),row('You',120,350,3,w=40)]
        with self.assertRaises(ValueError): m.settings_category(rows,400,981)
    def test_duplicate_header_rejected(self):
        rows=[row('Settings',136,129,w=72),row('You',132,210,2,w=40),row('Settings',60,565,3,w=72)]
        with self.assertRaises(ValueError): m.settings_category(rows,400,981)
    def test_you_outside_actual_category_row_rejected(self):
        rows=[row('Settings',136,129,w=72),row('You',132,500,2,w=40)]
        with self.assertRaises(ValueError): m.settings_category(rows,400,981)
    def test_fused_you_not_exact_category(self):
        rows=[row('Settings',136,129,w=72),row('You',132,210,2,w=40),row('other',190,210,2)]
        self.assertIsNone(m.settings_category(rows,400,981))
    def test_fused_placeholder_is_positive_phrase_not_click(self):
        rows=[row('Search',400,182,w=55),row('settings...',460,182,w=80),row('icon',550,182)]
        self.assertEqual(m.find(rows,m.words('Search settings...'),True,1600,981),[])
        self.assertEqual(m.find(rows,m.words('Search settings...'),False,1600,981),[(470,192)])
    def test_duplicate_placeholder_fails_unique(self):
        rows=[row('Search',400,182,w=55),row('settings...',460,182,w=80),row('Search',400,282,2,w=55),row('settings...',460,282,2,w=80)]
        self.assertEqual(len(m.find(rows,m.words('Search settings...'),False,1600,981)),2)

class MixedModes(unittest.TestCase):
    def exact(self):
        return [row('Settings',136,129,w=72),row('You',132,210,2,w=40)]
    def fused(self):
        return self.exact() + [row('icon',95,129),row('icon',100,210,2)]
    def result(self,rows):
        return m.settings_category(rows,400,981,require_exact=False)
    def test_exact_11_and_fused_6_at_observed_anchors(self):
        self.assertEqual(self.result(self.exact()),(152,220,1,172,139))
        self.assertEqual(self.result(self.fused()),(152,220,0,172,139))
        self.assertTrue(m.matching_settings_categories(self.result(self.exact()),self.result(self.fused())))
    def test_neither_mode_exact_refused(self):
        self.assertFalse(m.matching_settings_categories(self.result(self.fused()),self.result(self.fused())))
    def test_single_mode_refused(self):
        self.assertFalse(m.matching_settings_categories(self.result(self.exact()),None))
    def test_conflicting_category_geometry(self):
        other=[row('Settings',136,129,w=72),row('You',132,235,2,w=40)]
        self.assertFalse(m.matching_settings_categories(self.result(self.exact()),self.result(other)))
    def test_conflicting_header_geometry(self):
        other=[row('Settings',136,150,w=72),row('You',132,210,2,w=40)]
        self.assertFalse(m.matching_settings_categories(self.result(self.exact()),self.result(other)))
    def test_duplicate_fused_words_not_hidden_by_exact_match(self):
        rows=self.exact()+[row('You',150,300,3,w=40),row('icon',100,300,3)]
        with self.assertRaises(ValueError): self.result(rows)

if __name__ == '__main__':
    unittest.main()
