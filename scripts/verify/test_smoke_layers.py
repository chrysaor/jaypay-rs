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

    def export(self):
        smoke_layers.audit(self.store, self.root, export=True)

    def test_only_export_strips_buildkit_locks(self):
        self.write()
        expected = {path for path in self.store.rglob("*") if path.is_file()}
        locks = self.store / "ingest-locks"
        locks.mkdir()
        for name in ("ab" * 32, "09" * 32):
            (locks / name).touch()
        self.assertRaises(ValueError, self.check)
        self.export()
        self.export()
        self.assertEqual(expected, {path for path in self.store.rglob("*") if path.is_file()})
        self.check()

    def test_export_rejects_unrecognized_files(self):
        self.write()
        locks = self.store / "ingest-locks"
        locks.mkdir()
        other = self.store / "other"
        other.mkdir()
        for path in (locks / ("a" * 63), locks / ("a" * 65), locks / ("A" * 64),
                     locks / ("g" * 64), other / ("a" * 64)):
            with self.subTest(path=path):
                path.touch()
                self.assertRaises(ValueError, self.export)
                path.unlink()

    def test_export_requires_empty_regular_lock_files(self):
        self.write()
        locks = self.store / "ingest-locks"
        locks.mkdir()
        lock = locks / ("a" * 64)
        lock.write_bytes(b"x")
        self.assertRaises(ValueError, self.export)
        lock.unlink()
        target = self.root / "empty"
        target.touch()
        lock.symlink_to(target)
        self.assertRaises(ValueError, self.export)
        lock.unlink()
        lock.hardlink_to(target)
        self.assertRaises(ValueError, self.export)
        lock.unlink()
        lock.mkdir()
        self.assertRaises(ValueError, self.export)
        (lock / ("b" * 64)).touch()
        self.assertRaises(ValueError, self.export)

    def test_export_preserves_existing_destination(self):
        self.write()
        locks = self.store / "ingest-locks"
        locks.mkdir()
        lock = locks / ("a" * 64)
        lock.touch()
        destination = self.root / "export-ingest-locks"
        destination.mkdir()
        self.assertRaises(ValueError, self.export)
        self.assertEqual(list(destination.iterdir()), [])
        self.assertTrue(lock.exists())

    def test_export_rejects_linked_lock_directory(self):
        self.write()
        target = self.root / "outside"
        target.mkdir()
        lock = target / ("a" * 64)
        lock.touch()
        (self.store / "ingest-locks").symlink_to(target, target_is_directory=True)
        self.assertRaises(ValueError, self.export)
        self.assertTrue(lock.exists())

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
