import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SANDBOX_CONFIG = ROOT / "tools" / "sandbox" / "clean-pc-install.wsb"


class SandboxConfigTests(unittest.TestCase):
    def test_networking_is_disabled_and_every_mapped_folder_is_read_only(self):
        configuration = ET.parse(SANDBOX_CONFIG).getroot()

        networking = configuration.find("Networking")
        self.assertIsNotNone(networking)
        self.assertEqual(networking.text, "Disable")

        mapped_folders = configuration.findall("./MappedFolders/MappedFolder")
        self.assertTrue(mapped_folders)
        for mapped_folder in mapped_folders:
            host_folder = mapped_folder.find("HostFolder")
            read_only = mapped_folder.find("ReadOnly")
            self.assertIsNotNone(host_folder)
            self.assertTrue(host_folder.text)
            self.assertIsNotNone(read_only)
            self.assertEqual(read_only.text, "true")


if __name__ == "__main__":
    unittest.main()
