import hashlib
from pathlib import Path
import tempfile
import unittest
import zlib

import game_anatomy


class ApiTests(unittest.TestCase):
    def setUp(self):
        self.temporary_directory = tempfile.TemporaryDirectory()
        self.path = Path(self.temporary_directory.name) / "fixture-ゲーム.nes"
        self.payload = b"portable Python wheel fixture"
        self.image = b"NES\x1a" + bytes(12) + self.payload
        self.path.write_bytes(self.image)

    def tearDown(self):
        self.temporary_directory.cleanup()

    def test_generate_hash_returns_identity_md5_for_pathlike(self):
        self.assertEqual(
            game_anatomy.generate_hash(self.path),
            hashlib.md5(self.payload).hexdigest(),
        )

    def test_game_info_returns_typed_metadata(self):
        self.assertEqual(
            game_anatomy.game_info(self.path),
            {
                "platform": "nes",
                "serial": None,
                "identity_md5": hashlib.md5(self.payload).hexdigest(),
                "file_crc32": f"{zlib.crc32(self.image):08x}",
                "file_md5": hashlib.md5(self.image).hexdigest(),
                "retroachievements_platform_id": 7,
            },
        )

    def test_game_info_omits_file_md5_for_headerless_roms(self):
        headerless = self.path.with_name("headerless.nes")
        headerless.write_bytes(self.payload)
        info = game_anatomy.game_info(headerless)
        self.assertEqual(info["identity_md5"], hashlib.md5(self.payload).hexdigest())
        self.assertNotIn("file_md5", info)

    def test_explicit_selection_overrides_img_fallback(self):
        image = self.path.with_suffix(".img")
        self.path.rename(image)
        self.assertEqual(
            game_anatomy.generate_hash(image),
            hashlib.md5(self.image).hexdigest(),
        )
        self.assertEqual(
            game_anatomy.generate_hash(image, platform="nes"),
            hashlib.md5(self.payload).hexdigest(),
        )

    def test_img_fallback_reports_unknown_platform(self):
        image = self.path.with_suffix(".img")
        self.path.rename(image)
        self.assertEqual(
            game_anatomy.game_info(image),
            {
                "platform": "unknown",
                "serial": None,
                "identity_md5": hashlib.md5(self.image).hexdigest(),
                "retroachievements_platform_id": 0,
            },
        )

    def test_game_boy_selectors_hash_header_bytes_even_with_a_nes_extension(self):
        for selector, console_id in (("gba", 5), ("gbc", 6), ("gb", 4)):
            with self.subTest(platform=selector):
                self.assertEqual(
                    game_anatomy.game_info(self.path, platform=selector),
                    {
                        "platform": selector,
                        "serial": None,
                        "identity_md5": hashlib.md5(self.image).hexdigest(),
                        "file_crc32": f"{zlib.crc32(self.image):08x}",
                        "retroachievements_platform_id": console_id,
                    },
                )

    def test_optional_cartridge_serial_does_not_change_checksum_scope(self):
        image = bytearray(0x150)
        image[0x13F:0x144] = b"APCJ\x80"

        game = self.path.with_suffix(".gbc")
        game.write_bytes(image)
        info = game_anatomy.game_info(game)

        self.assertEqual(info["serial"], "APCJ")
        self.assertEqual(info["identity_md5"], hashlib.md5(image).hexdigest())
        self.assertEqual(info["file_crc32"], f"{zlib.crc32(image):08x}")

    def test_raw_cartridges_hash_all_bytes_by_extension_or_selector(self):
        for extension, selector, console_id in (
            (".A26", "atari2600", 25),
            (".SmS", "sms", 11),
            (".GG", "gg", 15),
        ):
            expected = {
                "platform": selector,
                "serial": None,
                "identity_md5": hashlib.md5(self.image).hexdigest(),
                "file_crc32": f"{zlib.crc32(self.image):08x}",
                "retroachievements_platform_id": console_id,
            }
            for suffix, platform in ((extension, None), (".bin", selector)):
                with self.subTest(suffix=suffix, platform=platform):
                    rom = self.path.with_suffix(suffix)
                    rom.write_bytes(self.image)
                    self.assertEqual(game_anatomy.game_info(rom, platform=platform), expected)
                    self.assertEqual(
                        game_anatomy.generate_hash(rom, platform=platform),
                        expected["identity_md5"],
                    )

    def test_wii_pathlike_hash_and_metadata(self):
        wad = self.path.with_suffix(".wad")
        image = bytearray(0x240)
        image[4:8] = b"Is\0\0"
        image[0x14:0x18] = (0x200).to_bytes(4, "big")

        wad.write_bytes(image)

        expected = {
            "platform": "wii",
            "serial": None,
            "identity_md5": "bf619eac0cdf3f68d496ea9344137e8b",
            "retroachievements_platform_id": 19,
        }

        for platform in (None, "wii"):
            with self.subTest(platform=platform):
                self.assertEqual(
                    game_anatomy.generate_hash(wad, platform=platform),
                    expected["identity_md5"],
                )
                self.assertEqual(game_anatomy.game_info(wad, platform=platform), expected)

    def test_gamecube_pathlike_hash_and_metadata(self):
        disc = self.path.with_name("ゲームキューブ.iso")
        image = bytearray(0x3104)
        image[:6] = b"GABE01"
        image[0x1C:0x20] = b"\xC2\x33\x9F\x3D"
        image[0x420:0x424] = (0x3000).to_bytes(4, "big")
        image[0x3000:0x3004] = (0x3100).to_bytes(4, "big")
        image[0x3090:0x3094] = (4).to_bytes(4, "big")
        image[0x3100:0x3104] = b"CODE"
        disc.write_bytes(image)

        expected = {
            "platform": "gamecube",
            "serial": "GABE01",
            "identity_md5": hashlib.md5(image[:0x2460] + b"CODE").hexdigest(),
            "retroachievements_platform_id": 16,
        }

        playlist = disc.with_suffix(".m3u")
        playlist.write_text(f"{disc.name}\nmissing.iso\n", encoding="utf-8")
        for path in (disc, playlist):
            for platform in (None, "gamecube"):
                with self.subTest(path=path, platform=platform):
                    self.assertEqual(
                        game_anatomy.generate_hash(path, platform=platform),
                        expected["identity_md5"],
                    )
                    self.assertEqual(game_anatomy.game_info(path, platform=platform), expected)

        disc.write_bytes(b"not a disc")
        with self.assertRaisesRegex(RuntimeError, "not a GameCube disc"):
            game_anatomy.generate_hash(disc, platform="gamecube")
        with self.assertRaisesRegex(RuntimeError, "not a GameCube disc"):
            game_anatomy.game_info(disc, platform="gamecube")

    def test_saturn_cue_hashes_only_the_track_one_header(self):
        disc = self.path.with_suffix(".cue")
        track = disc.with_suffix(".bin")
        header = b"SEGA SEGASATURN " + bytes(496)
        track.write_bytes(header + bytes(1536))
        disc.write_text(
            f'FILE "{track.name}" BINARY\nTRACK 01 MODE1/2048\nINDEX 01 00:00:00\n',
            encoding="utf-8",
        )
        expected = {
            "platform": "saturn",
            "serial": None,
            "identity_md5": hashlib.md5(header).hexdigest(),
            "retroachievements_platform_id": 39,
        }
        for platform in (None, "saturn"):
            with self.subTest(platform=platform):
                self.assertEqual(game_anatomy.game_info(disc, platform=platform), expected)
                self.assertEqual(
                    game_anatomy.generate_hash(disc, platform=platform), expected["identity_md5"]
                )

        track.write_bytes(bytes(2048))
        with self.assertRaisesRegex(RuntimeError, "not a Sega Saturn disc"):
            game_anatomy.game_info(disc, platform="saturn")

    def test_saturn_layout_override_and_truncated_raw_header(self):
        disc = self.path.with_suffix(".cue")
        track = disc.with_suffix(".bin")
        disc.write_text(
            f'FILE "{track.name}" BINARY\nTRACK 01 MODE2/2352\nINDEX 01 00:00:00\n',
            encoding="utf-8",
        )
        header = b"SEGA SEGASATURN " + bytes(496)
        image = bytearray(24 * 2352)
        image[16:528] = header
        toc = 16 * 2352
        image[toc:toc + 16] = b"\0" + b"\xff" * 10 + b"\0\0\x02\x16\x01"
        track.write_bytes(image)
        expected = hashlib.md5(header).hexdigest()
        for platform in (None, "saturn"):
            self.assertEqual(game_anatomy.generate_hash(disc, platform=platform), expected)
            self.assertEqual(game_anatomy.game_info(disc, platform=platform), {
                "platform": "saturn", "retroachievements_platform_id": 39,
                "identity_md5": expected, "serial": None,
            })

        track.write_bytes(bytes(24) + header[:-1])
        for function in (game_anatomy.generate_hash, game_anatomy.game_info):
            with self.assertRaisesRegex(RuntimeError, "truncated track 1 header"):
                function(disc, platform="saturn")

    def test_supported_platforms_are_the_accepted_selectors(self):
        self.assertEqual(
            game_anatomy.SUPPORTED_PLATFORMS,
            (
                "ps1",
                "ps2",
                "psp",
                "snes",
                "nes",
                "nds",
                "gba",
                "gbc",
                "gb",
                "megadrive",
                "arcade",
                "n64",
                "wii",
                "gamecube",
                "atari2600",
                "saturn",
                "sms",
                "gg",
            ),
        )

    def test_errors_are_mapped_for_python_callers(self):
        with self.assertRaisesRegex(ValueError, "supported platforms: ps1, ps2"):
            game_anatomy.generate_hash(self.path, platform="unknown")
        with self.assertRaises(RuntimeError):
            game_anatomy.game_info(self.path.with_name("missing.nes"))


if __name__ == "__main__":
    unittest.main()
