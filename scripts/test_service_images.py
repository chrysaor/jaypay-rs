import pathlib
import tempfile
import unittest

import service_images

DIGEST = "sha256:" + "a" * 64


def write(root, text):
    path = pathlib.Path(root) / service_images.PATH
    path.parent.mkdir(parents=True)
    path.write_text(text, encoding="utf-8")


class ServiceImagesTest(unittest.TestCase):
    def test_a_released_image_is_pulled_and_a_working_tree_image_is_built(self):
        with tempfile.TemporaryDirectory() as root:
            write(root, "services:\n"
                        "  banking-service:\n"
                        f"    image: ghcr.io/chrysaor/jaypay-banking-service:v0.9.0@{DIGEST}\n"
                        "    pull_policy: missing\n"
                        "  money-service:\n"
                        "    image: jaypay/money-service\n"
                        "    pull_policy: never\n")
            self.assertEqual(service_images.pulled(root), ["banking-service"])
            self.assertEqual(service_images.built(root), ["money-service"])

    def test_a_released_image_without_its_digest_is_refused(self):
        with tempfile.TemporaryDirectory() as root:
            write(root, "services:\n"
                        "  banking-service:\n"
                        "    image: ghcr.io/chrysaor/jaypay-banking-service:v0.9.0\n"
                        "    pull_policy: missing\n")
            with self.assertRaisesRegex(SystemExit, "banking-service must pull a released image by digest"):
                service_images.load(root)

    def test_a_working_tree_image_of_another_name_is_refused(self):
        with tempfile.TemporaryDirectory() as root:
            write(root, "services:\n"
                        "  money-service:\n"
                        "    image: jaypay/banking-service\n"
                        "    pull_policy: never\n")
            with self.assertRaisesRegex(SystemExit, "money-service must pull a released image by digest"):
                service_images.load(root)

    def test_a_key_the_charts_do_not_read_is_refused(self):
        with tempfile.TemporaryDirectory() as root:
            write(root, "services:\n"
                        "  money-service:\n"
                        "    image: jaypay/money-service\n"
                        "    pull_policy: never\n"
                        "    build: ../../backend\n")
            with self.assertRaisesRegex(SystemExit, "and nothing else"):
                service_images.load(root)


if __name__ == "__main__":
    unittest.main()
