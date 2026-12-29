import hashlib
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest

import smoke_layers


class Layers(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.store = self.root / "transfer"
        self.blobs = self.store / "blobs/sha256"
        self.blobs.mkdir(parents=True)
        self.stubs = self.root / "stubs"
        self.stubs.mkdir()
        (self.stubs / "main.rs").write_bytes(b"fn main() {}\n")
        (self.root / "packages").write_bytes(b"make-1\n")
        self.items = {"backend/main.rs": b"fn main() {}\n", "smoke-packages": b"make-1\n"}

    def blob(self, data):
        digest = hashlib.sha256(data).hexdigest()
        (self.blobs / digest).write_bytes(data)
        return {"digest": "sha256:" + digest, "size": len(data)}

    def write(self, broken=False):
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w") as archive:
            for name, data in self.items.items():
                entry = tarfile.TarInfo(name)
                entry.size = len(data)
                archive.addfile(entry, io.BytesIO(data))
        layer = self.blob(buf.getvalue())
        layers = [] if broken else [{"blob": layer["digest"], "parent": -1}]
        records = [{"digest": layer["digest"], "layers": [{"layer": 0}]}]
        config = self.blob(json.dumps({"layers": layers, "records": records}).encode())
        config["mediaType"] = "application/vnd.buildkit.cacheconfig.v0"
        manifest = {"config": config, "layers": [layer]}
        index = {"manifests": [self.blob(json.dumps(manifest).encode())]}
        (self.store / "index.json").write_text(json.dumps(index))

    def check(self):
        smoke_layers.audit(self.store, self.root)

    def test_valid_then_corrupted(self):
        self.write()
        self.check()
        next(self.blobs.iterdir()).write_bytes(b"")
        self.assertRaises(ValueError, self.check)

    def test_cache_config_must_reference_manifest_layers(self):
        self.write(broken=True)
        self.assertRaises(ValueError, self.check)

    def test_unsafe_content(self):
        for name in ("backend/main.rs", "backend/src/lib.rs", "source/app", ".env",
                     "backend/target/.env", "../file", "smoke-packages", "service"):
            with self.subTest(name=name):
                for path in self.blobs.iterdir():
                    path.unlink()
                previous = self.items.copy()
                self.items[name] = b"unexpected"
                self.write()
                self.assertRaises(ValueError, self.check)
                self.items = previous

    def test_missing_inventory(self):
        del self.items["smoke-packages"]
        self.write()
        self.assertRaises(ValueError, self.check)

    def test_key_covers_generated_paths_and_tools(self):
        recipe = self.root / "Dockerfile"
        recipe.write_bytes(b"recipe")
        def key():
            return smoke_layers.key(self.root, [recipe])
        original = key()
        (self.stubs / "lib.rs").touch()
        self.assertNotEqual(original, key())
        previous = key()
        (self.root / "packages").write_bytes(b"make-2\n")
        self.assertNotEqual(previous, key())
        previous = key()
        recipe.write_bytes(b"changed")
        self.assertNotEqual(previous, key())
