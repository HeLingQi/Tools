"""Pass --reference after the binary to skip Rust-specific safety checks."""
import base64, html, http.client, json, re, socket, subprocess, sys, tempfile, time
from pathlib import Path
from xml.etree import ElementTree as ET

binary = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp) / 'share'
    root.mkdir()
    (root / '子 &').mkdir()
    (root / '子 &' / 'x.txt').write_text('abc')
    for name in ('file.txt', '.dot', 'hidden', 'ignore'):
        (root / name).write_text('abcdef')
    (root / 'outside').symlink_to(Path(tmp) / 'config.json')
    config = Path(tmp) / 'config.json'
    config.write_text(json.dumps(dict(WorkFolder=str(root), Endpoint='/share', WebDAV=True,
        AuthItem='u:p@/private|u:p@/file.txt.link', HideFile='^hidden$', IgnoreFile='^ignore$', FolderSize=True,
        RedirectItem='/private/link;https://example.org/|/file.txt.link;https://example.org/private')))
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        port = s.getsockname()[1]
    p = subprocess.Popen([binary, '-q', '-port', str(port), '-c', config], cwd=tmp)
    def req(path='', status=200, method='GET', **headers):
        c = http.client.HTTPConnection('127.0.0.1', port, timeout=3)
        c.request(method, '/share' + path, headers=headers)
        r = c.getresponse()
        data = r.read()
        c.close()
        assert r.status == status, (method, path, r.status, data[:80])
        return r.headers, data
    try:
        for _ in range(100):
            assert p.poll() is None, 'server exited before accepting requests'
            try:
                _, body = req()
                break
            except ConnectionRefusedError:
                time.sleep(.03)
        else:
            raise TimeoutError()
        files = json.loads(base64.b64decode(html.unescape(re.search('data-files="([^"]+)"', body.decode())[1])))
        assert [i['name'] for i in files] == ['%E5%AD%90%20&', 'file.txt', 'file.txt.link', 'private'], files
        assert files[0]['size'] == '3.00 B' and files[0]['folder']
        assert req('/%E5%AD%90%20&/x.txt')[1] == b'abc'
        for path in ('other', '/outside', '/ignore', '/%2e%2e/config.json'):
            req(path, 404)
        req('/hidden')
        req('/private/link', 401)
        assert req('/private/link', 302, Authorization='Basic dTpw')[0]['Location'] == 'https://example.org/'
        assert req(method='OPTIONS', status=204)[0]['DAV'] == '1'
        req(method='PUT', status=405)
        for path, depth, count in [('', '1', 5), ('', '0', 1), ('/file.txt', '1', 1)]:
            xml = req(path, 207, 'PROPFIND', Depth=depth)[1]
            assert len(ET.fromstring(xml)) == count
        h, data = req('/file.txt', method='HEAD')
        assert not data and h['Content-Length'] == '6' and 'attachment' in h['Content-Disposition']
        assert 'Content-Disposition' not in req('/file.txt?preview=1')[0]
        assert 'Content-Disposition' in req('/file.txt?preview=1&raw=1')[0]
        assert req('/file.txt', 206, Range='bytes=1-3')[1] == b'bcd'
        req('/file.txt', 416, Range='bytes=90-')
        assert req('/file.txt', Range='bytes=1-3', **{'If-Range': 'Thu, 01 Jan 1970 00:00:00 GMT'})[1] == b'abcdef'
        req('/file.txt', 304, **{'If-Modified-Since': h['Last-Modified']})
        if '--reference' not in sys.argv:
            assert files[2]['url'] == '/share/file.txt.link', files[2]
            req('/file.txt.link', 401)
            (root / 'page.html').write_text('<p>Preview</p>')
            headers, _ = req('/page.html?preview=1')
            assert headers.get('Content-Security-Policy') == 'sandbox'
            assert headers.get('X-Content-Type-Options') == 'nosniff'
            for length in (5, 6, 7):
                h, data = req('/file.txt', 206, Range=f'bytes=-{length}')
                assert data == b'abcdef'[-length:] and h['Content-Range'] == f'bytes {max(6-length, 0)}-5/6'
            req('/file.txt', 416, Range='bytes=6-')
            h, _ = req('/file.txt', method='HEAD', Range='bytes=1-3')
            assert h['Content-Length'] == '6' and 'Content-Range' not in h
            (root / 'empty').touch()
            h, data = req('/empty', Range='bytes=0-')
            assert not data and 'Content-Range' not in h
            (root / 'bad\x01name').touch()
            xml = ET.fromstring(req('', 207, 'PROPFIND')[1])
            assert '/share/bad%01name' in [e.text for e in xml.iter('{DAV:}href')]
        print(binary.name, 'HTTP checks passed')
    finally:
        p.terminate()
        p.wait(timeout=5)

    modes = [(['-i', ''], 207), (['-i', '', '-webdav=false'], 404), (['-webdav=false'], 200)]
    template = Path(tmp) / 'legacy.html'
    if '--reference' not in sys.argv:
        template.write_text('<script>var data=["{{.RootPath}}","{{.CurrentPath}}","{{.RawData}}"];</script>')
        modes.append((['-i', str(template)], 200))
    for flags, code in modes:
        p = subprocess.Popen([binary, '-q', '-port', str(port), '-c', config, *flags], cwd=tmp)
        try:
            for _ in range(100):
                assert p.poll() is None
                try:
                    req(status=code)
                    break
                except ConnectionRefusedError:
                    time.sleep(.03)
            else:
                raise TimeoutError()
            if str(template) in flags:
                page = req('/%E5%AD%90%20&')[1].decode()
                values = json.loads(page.split('var data=')[1].split(';</script>')[0])
                assert values[:2] == ['/share', '/子 &']
                assert json.loads(base64.b64decode(values[2]))[0]['name'] == 'x.txt'
                (root / 'line\n"<>').mkdir()
                page = req('/line%0A%22%3C%3E')[1].decode()
                assert json.loads(page.split('var data=')[1].split(';</script>')[0])[1] == '/line\n"<>'
            if '-webdav=false' in flags:
                req(method='PROPFIND', status=405)
            assert req('/file.txt')[1] == b'abcdef'
        finally:
            p.terminate()
            p.wait(timeout=5)
    print(binary.name, 'view mode checks passed')
