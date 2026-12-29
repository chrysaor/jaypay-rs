import io,tomllib
import json,hashlib,tarfile,sys,os,time,tempfile
from pathlib import Path
root=Path(os.environ['J'])
cache=root/'dependency-cache'
pin=root/'audited-index'
def sha(f):
    with f.open('rb') as s:return hashlib.file_digest(s,'sha256').hexdigest()
def audit(store,deep):
    start=time.monotonic()
    index=store/'index.json'
    if pin.exists():assert sha(index)==pin.read_text()
    manifest,=json.loads(index.read_text())['manifests']
    files=set()
    def blob(desc):
        a,h=desc['digest'].split(':')
        assert a=='sha256' and len(h)==64 and h.isalnum()
        p=store/'blobs'/a/h
        assert not p.is_symlink() and p.stat().st_size==desc['size'] and sha(p)==h
        files.add(p)
        return p
    m=json.loads(blob(manifest).read_bytes())
    assert 'buildkit.cacheconfig' in m['config']['mediaType']
    blob(m['config'])
    stubs=0
    packages,fixtures=[],[]
    for layer in m['layers']:
        path=blob(layer)
        if not deep:continue
        with tarfile.open(path,'r|*') as tar:
            for f in tar:
                n=f.name.removeprefix('./')
                assert not n.startswith(('source/','skeleton/','/')) and '..' not in Path(n).parts
                if n=='usr/local/cargo/registry/cache/index.crates.io-1949cf8c6b5b557f/sqlx-0.9.1.crate':
                    packages.append(tar.extractfile(f).read())
                if n=='usr/local/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/sqlx-0.9.1/tests/.env':
                    fixtures.append(tar.extractfile(f).read())
                    continue
                assert not n.endswith(('/.env','/.cargo/credentials.toml','/.docker/config.json','/credentials.toml'))
                if n.startswith('backend/') and not n.startswith('backend/target/') and not f.isdir():
                    assert f.isfile()
                    if n.endswith('.rs'):
                        assert f.size<=16 and tar.extractfile(f).read() in (b'',b'fn main() {}\n')
                        stubs+=1
                    else:
                        assert Path(n).name in ('Cargo.lock','Cargo.toml','rust-toolchain.toml')
                        assert Path(n).read_bytes()==tar.extractfile(f).read()
    assert files==set((store/'blobs/sha256').iterdir())
    if deep:
        pkg,=packages
        fixture,=fixtures
        info,=[v for v in tomllib.loads(Path('backend/Cargo.lock').read_text())['package'] if v['name']=='sqlx' and v['version']=='0.9.1']
        assert hashlib.sha256(pkg).hexdigest()==info['checksum']
        with tarfile.open(fileobj=io.BytesIO(pkg)) as crate:
            assert fixture==crate.extractfile('sqlx-0.9.1/tests/.env').read()
        print('validated upstream SQLx test fixture against locked archive')
        assert stubs>=11
        pin.write_text(sha(index))
    print('checked blobs',len(files),'bytes',sum(p.stat().st_size for p in files),'stubs',stubs,'seconds',round(time.monotonic()-start,2),flush=True)
if __name__=='__main__':
    audit(cache,True)
    with tempfile.TemporaryDirectory() as d:
        d=Path(d)
        for state in ('missing','partial','corrupt'):
            if state=='partial':(d/'index.json').write_bytes((cache/'index.json').read_bytes())
            if state=='corrupt':(d/'index.json').write_bytes(b'{}')
            try:audit(d,False)
            except (AssertionError,FileNotFoundError):print('rejected',state)
            else:raise RuntimeError(state)
