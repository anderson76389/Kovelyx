import copy
import unittest
import importlib.util
from pathlib import Path
spec=importlib.util.spec_from_file_location("verify_wayland",Path(__file__).with_name("verify-wayland.py"))
module=importlib.util.module_from_spec(spec); spec.loader.exec_module(module)
verify_output, select, labels=module.verify_output, module.select, module.labels

OUTPUTS = [{"name":"HEADLESS-1","active":True,"scale":1.0,
            "rect":{"x":0,"y":0,"width":1600,"height":1000}}]
SEATS = [{"name":"seat0"}]
VIEW = {"type":"con","id":9,"pid":123,"shell":"xdg_shell","visible":True,"focused":True,
        "rect":{"x":0,"y":0,"width":1600,"height":1000},"nodes":[],"floating_nodes":[]}

def tree(nodes):
    return {"type":"root","nodes":[{"type":"output","name":"HEADLESS-1","nodes":[
        {"type":"workspace","nodes":nodes, "floating_nodes":[]}]}]}

class WaylandProof(unittest.TestCase):
    def setUp(self):
        self.output=verify_output(OUTPUTS,SEATS)

    def test_exact_native_view(self):
        self.assertEqual(select(tree([VIEW]),self.output,123),9)

    def test_foreign_views_or_wrong_pid_rejected(self):
        for nodes, pid in [([VIEW],456),([VIEW,dict(VIEW,id=10,pid=456)],123),([VIEW,dict(VIEW,id=10)],123)]:
            with self.assertRaises(ValueError):
                select(tree(nodes),self.output,pid)

    def test_foreign_protocol_focus_visibility_and_bounds(self):
        cases=[dict(VIEW,shell="xwayland"),dict(VIEW,focused=False),
               dict(VIEW,visible=False),dict(VIEW,rect=dict(VIEW["rect"],width=0)),
               dict(VIEW,rect=dict(VIEW["rect"],x=-1)),dict(VIEW,id="9")]
        for node in cases:
            with self.subTest(node=node), self.assertRaises(ValueError):
                select(tree([node]),self.output,123)

    def test_wrong_output_and_seat(self):
        for outputs,seats in [([dict(OUTPUTS[0],name="DP-1")],SEATS),
                             ([*OUTPUTS,dict(OUTPUTS[0],name="HEADLESS-2")],SEATS),
                             (OUTPUTS,[*SEATS,{"name":"seat1"}]),
                             (OUTPUTS,[{"name":"foreign-seat"}])]:
            with self.subTest(outputs=outputs,seats=seats), self.assertRaises(ValueError):
                verify_output(outputs,seats)

    def test_floating_container_context(self):
        t=tree([])
        t["nodes"][0]["nodes"][0]["floating_nodes"]=[VIEW]
        self.assertEqual(select(t,self.output,123),9)

    def test_labels_fail_closed_and_optional_home_text(self):
        self.assertEqual(labels("Home\nNo content sources\nAdd an addon to browse"),(True,True))
        self.assertEqual(labels("No content sources\nAdd an addon"),(True,False))
        self.assertEqual(labels("Home\nAdd an addon"),(False,True))
        self.assertEqual(labels("Home\nNo content sources"),(False,True))

if __name__=="__main__":
    unittest.main()
