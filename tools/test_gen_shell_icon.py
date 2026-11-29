import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from pathlib import Path


TOOLS = Path(__file__).resolve().parent
GENERATOR = TOOLS / "gen_shell_icon.py"
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
DISC = (56, 189, 248, 255)


class ShellIconTest(unittest.TestCase):
    def setUp(self):
        self.folder = Path(tempfile.mkdtemp(dir=TOOLS))
        self.outputs = []
        self.addCleanup(self.remove_folder)

    def remove_folder(self):
        for output in self.outputs:
            for name in ("icon.png", "icon.ico"):
                path = output / name
                if path.exists():
                    path.unlink()
            output.rmdir()
        self.folder.rmdir()

    def generate(self, name):
        output = self.folder / name
        output.mkdir()
        self.outputs.append(output)
        subprocess.run([sys.executable, str(GENERATOR), str(output)], check=True)
        return output

    def png_chunks(self, data):
        self.assertTrue(data.startswith(PNG_SIGNATURE))
        offset = len(PNG_SIGNATURE)
        chunks = []
        while offset < len(data):
            length, = struct.unpack_from(">I", data, offset)
            end = offset + 12 + length
            self.assertLessEqual(end, len(data))
            tag = data[offset + 4 : offset + 8]
            payload = data[offset + 8 : end - 4]
            checksum, = struct.unpack_from(">I", data, end - 4)
            self.assertEqual(checksum, zlib.crc32(tag + payload) & 0xFFFFFFFF)
            chunks.append((tag, payload))
            offset = end
        self.assertEqual(offset, len(data))
        return chunks

    def test_generates_valid_deterministic_icons(self):
        first = self.generate("first")
        second = self.generate("second")
        png = (first / "icon.png").read_bytes()
        chunks = self.png_chunks(png)
        self.assertEqual(chunks[0][0], b"IHDR")
        self.assertEqual(struct.unpack(">II", chunks[0][1][:8]), (128, 128))
        self.assertEqual(chunks[-1], (b"IEND", b""))

        rows = zlib.decompress(b"".join(payload for tag, payload in chunks if tag == b"IDAT"))
        stride = 1 + 128 * 4
        self.assertEqual(len(rows), 128 * stride)
        self.assertEqual(rows[:5], b"\x00\x00\x00\x00\x00")
        middle = (128 // 2) * stride + 1 + (128 // 2) * 4
        self.assertEqual(rows[middle : middle + 4], bytes(DISC))

        ico = (first / "icon.ico").read_bytes()
        reserved, icon_type, count = struct.unpack_from("<HHH", ico)
        self.assertEqual((reserved, icon_type, count), (0, 1, 3))
        self.assertGreaterEqual(len(ico), 6 + 16 * count)
        for index in range(count):
            _, _, _, _, _, _, size, offset = struct.unpack_from("<BBBBHHII", ico, 6 + 16 * index)
            self.assertGreater(size, 0)
            self.assertGreaterEqual(offset, 6 + 16 * count)
            self.assertLessEqual(offset + size, len(ico))

        self.assertEqual(png, (second / "icon.png").read_bytes())
        self.assertEqual(ico, (second / "icon.ico").read_bytes())


if __name__ == "__main__":
    unittest.main()
