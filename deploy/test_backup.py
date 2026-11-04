import tarfile
import tempfile
import unittest
import uuid
from pathlib import Path

import backup


class UploadBackupTest(unittest.TestCase):
    def test_archives_committed_files_but_not_partial_uploads(self):
        with tempfile.TemporaryDirectory() as root:
            data = Path(root) / "uploads"
            data.mkdir()
            name = str(uuid.uuid4())
            (data / name).write_bytes(b"committed")
            (data / "in-progress.part").write_bytes(b"not committed")
            archive = Path(root) / "uploads.tar"
            backup.archive_uploads(data, archive, str(data / name))
            with tarfile.open(archive) as result:
                self.assertEqual(result.getnames(), [name])
                self.assertEqual(result.extractfile(name).read(), b"committed")

    def test_missing_and_external_references_fail_closed(self):
        with tempfile.TemporaryDirectory() as root:
            data = Path(root) / "uploads"
            data.mkdir()
            outside = Path(root) / str(uuid.uuid4())
            outside.write_bytes(b"outside")
            for path in (outside, data / str(uuid.uuid4())):
                with self.subTest(path=path), self.assertRaises(RuntimeError):
                    backup.archive_uploads(data, Path(root) / "uploads.tar", str(path))


if __name__ == "__main__":
    unittest.main()
