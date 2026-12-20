import errno
import hashlib
import os
from pathlib import Path
import shutil
import tempfile


def file_hash(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").digest()


def same_contents(source, target):
    return (not target.is_symlink() and target.is_file() and
            (source.samefile(target) or
             (source.stat().st_size == target.stat().st_size and file_hash(source) == file_hash(target))))


def copy_exclusive(source, target):
    try:
        os.link(source, target)
        return
    except OSError as error:
        if error.errno not in (errno.ENOTSUP, errno.EOPNOTSUPP, errno.EXDEV):
            raise

    with tempfile.NamedTemporaryFile(dir=target.parent, prefix=".video-", delete=False) as output:
        temporary = Path(output.name)
    try:
        shutil.copyfile(source, temporary)
        if not same_contents(source, temporary):
            raise OSError("Video copy failed integrity verification")
        with target.open("xb") as reserved:
            try:
                os.replace(temporary, target)
            except OSError:
                if target.exists() and target.stat().st_ino == os.fstat(reserved.fileno()).st_ino:
                    target.unlink()
                raise
    finally:
        temporary.unlink(missing_ok=True)
