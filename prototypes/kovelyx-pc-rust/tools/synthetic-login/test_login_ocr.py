import importlib.util
import pathlib
import unittest
spec=importlib.util.spec_from_file_location('selector',pathlib.Path(__file__).with_name('check-login-ocr.py'))
m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m)

def row(text,x,y,line,conf=95,width=70,height=22):
    return dict(level='5',text=text,conf=str(conf),left=str(x),top=str(y),width=str(width),height=str(height),page_num='1',block_num='1',par_num='1',line_num=str(line))
def positive():
    return [row('Welcome',90,200,1),row('Back',170,200,1),row('Email',90,290,2),row('Password',90,360,3),row('Sign',90,440,4),row('In',170,440,4)]
class Test(unittest.TestCase):
    def baseline(self): return m.labels(positive(),800,981,'initial')
    def bad(self,rows,stage='initial',baseline=None):
        with self.assertRaises(ValueError): m.labels(rows,800,981,stage,baseline)
    def test_exact_coordinates(self):
        boxes=self.baseline(); self.assertEqual(m.coordinate(boxes['email'],800,1600,981),(925,301)); self.assertEqual(m.coordinate(boxes['sign in'],800,1600,981),(965,451))
    def test_duplicate_email(self): self.bad(positive()+[row('Email',220,600,5)])
    def test_no_password(self): self.bad([r for r in positive() if r['text']!='Password'])
    def test_icon_before_a_field(self):
        rows=positive();rows.insert(3,row('@',60,360,3,91,20))
        self.assertEqual(m.labels(rows,800,981,'initial'),self.baseline())
        rows[3]['text']='New';self.bad(rows)
    def test_caret_before_the_label(self):
        rows=positive();rows[3].update(text='[Password',left='88',top='355',width='72',height='33')
        self.assertIn('password',m.labels(rows,800,981,'email-entered',self.baseline()))
        for change in ({'text':'Password'},{'left':'80'},{'top':'350'}):
            moved=positive();moved[3]=rows[3]|change;self.bad(moved,'email-entered',self.baseline())
        rows[5]['text']='|In';self.bad(rows,'email-entered',self.baseline())
    def test_wrong_order(self):
        rows=positive();rows[3]['top']='100';self.bad(rows)
    def test_outside_crop(self):
        rows=positive();rows[3]['left']='900';self.bad(rows)
    def test_weak_confidence(self):
        rows=positive();rows[3]['conf']='10';self.bad(rows)
    def test_wrong_sign_in_link(self): self.bad(positive()+[row('with',250,440,4,10),row('Link',325,440,4,10)])
    def test_split_link(self): self.bad(positive()+[row('with',90,465,5),row('Link',170,465,5)])
    def test_password_placeholder_disappears_only_after_entry(self):
        rows=[r for r in positive() if r['text'] not in ('Email','Password')]
        self.bad(rows,'email-entered',self.baseline())
        self.assertIn('sign in',m.labels(rows,800,981,'password-entered',self.baseline()))
    def test_moved_button(self):
        rows=positive();rows[-1]['top']='460';self.bad(rows,'password-entered',self.baseline())
    def test_duplicate_sign_in(self): self.bad(positive()+[row('Sign',90,600,5),row('In',170,600,5)])
    def test_bad_click_coordinates(self):
        with self.assertRaises(ValueError): m.coordinate((900,100,1000,120),800,1600,981)
if __name__=='__main__':unittest.main()
