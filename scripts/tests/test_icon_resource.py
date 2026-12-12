"""Small structural tests for native resource validation, using the real source ICO."""
from pathlib import Path
import struct
import sys
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from icon_resource import read_ico, validate_group


class IconResourceTests(unittest.TestCase):
    def setUp(self):
        self.raw=(Path(__file__).resolve().parents[2]/"assets/process-monitor.ico").read_bytes()
        self.source=read_ico(self.raw)
        self.frames={i+1:payload for i,payload in enumerate(self.source.values())}
        self.group=struct.pack("<HHH",0,1,len(self.source))+b"".join(
            struct.pack("<BBBBHHIH",n%256,n%256,0,0,1,32,len(payload),i+1)
            for i,(n,payload) in enumerate(self.source.items()))

    def test_exact_native_group_including_256(self):
        self.assertIn(256,self.source)
        self.assertEqual(validate_group(self.group,self.frames.get,self.source),sorted(self.source))

    def test_reject_duplicate_and_missing_entries(self):
        duplicate=self.group[:20]+self.group[6:20]+self.group[34:]
        for group in (duplicate,self.group[:-14],self.group[:4]+b"\x04\x00"+self.group[6:]):
            with self.assertRaises(ValueError):validate_group(group,self.frames.get,self.source)

    def test_reject_wrong_payload_even_with_matching_length(self):
        wrong=dict(self.frames)
        wrong[1]=bytes([wrong[1][0]^1])+wrong[1][1:]
        with self.assertRaises(ValueError):validate_group(self.group,wrong.get,self.source)

    def test_reject_invalid_ico_directory(self):
        for raw in (self.raw[:5],self.raw[:-1],self.raw[:18]+b"\x00\x00\x00\x00"+self.raw[22:]):
            with self.assertRaises(ValueError):read_ico(raw)
