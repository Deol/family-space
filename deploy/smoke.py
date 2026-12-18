"""Run only on a disposable Linux Docker host. Uses synthetic records and CC0 test files."""
import hashlib
import http.client
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import uuid

base = Path(__file__).resolve().parents[1]


def smoke(root):
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    uid, gid = os.getuid() or 10001, os.getgid() or 10001
    for sub in ['keys', 'inbox', 'reports', 'media', 'state']:
        (root / sub).mkdir(mode=0o700)
        os.chown(root / sub, uid, gid)
    for f in (base / 'native/media').iterdir():
        if f.suffix in {'.jpg', '.mp4', '.mp3'}:
            shutil.copyfile(f, root / 'inbox' / f.name)
    manifest = json.loads((base / 'preflight/examples/two-sources.json').read_bytes())
    body = '  👩🏽‍🚀🇨🇳👨‍👩‍👧‍👦❤️\n𠮷 + e\u0301 和 é  '
    source = manifest['sources'][0]
    source['comments'][0].update(body=body, time_raw='2025-04-13T12:31:24.456789+08:00')
    (root / 'inbox/sample.json').write_text(json.dumps(manifest, ensure_ascii=False), encoding='utf8')
    for f in (root / 'inbox').iterdir():
        os.chown(f, uid, gid)
        f.chmod(0o600)
    env = dict(os.environ, FAMILY_ROOT=str(root), FAMILY_UID=str(uid), FAMILY_GID=str(gid), FAMILY_PORT=str(port))
    project = 'fs-test-' + uuid.uuid4().hex[:12]

    def compose(*args):
        cmd = ['docker', 'compose', '-p', project, '-f', str(base / 'deploy/compose.yaml'), *args]
        return subprocess.check_output(cmd, env=env, text=True, timeout=60)

    def tool(name, *args):
        return [json.loads(line) for line in compose('run', '--rm', '-T', '--no-deps', name, *args).splitlines() if line.startswith('{')]

    def get(path, status=200, auth='owner', message=None, headers=None, binary=False):
        h = dict(headers or {})
        if auth:
            h['Authorization'] = 'Bearer ' + (root / 'keys' / auth).read_text().strip()
        if message is not None:
            h['Content-Type'] = 'application/json'
        conn = http.client.HTTPConnection('127.0.0.1', port, timeout=8)
        try:
            conn.request('GET' if message is None else 'POST', path,
                         None if message is None else json.dumps(message, ensure_ascii=False).encode(), h)
            response = conn.getresponse()
            data = response.read()
            assert response.status == status, (response.status, status)
            return data if binary or not data else json.loads(data)
        finally:
            conn.close()

    def start():
        compose('up', '--wait', '--force-recreate', 'server')
        subprocess.run(['curl', '--silent', '--fail', '--max-time', '5', '--retry-connrefused', '--retry', '3',
                        '--noproxy', '*', f'http://127.0.0.1:{port}/health'], check=True, stdout=subprocess.DEVNULL)

    try:
        tool('admin', 'init')
        owner, relative = [tool('admin', 'issue', '--role', role, '--name', name, '--out', '/keys/' + role)[0]
                           for role, name in [('owner', '爸爸'), ('commenter', '外婆👵')]]
        # Import a separate offline history before testing the older v1 manifest path.
        notes = root / 'inbox/history.jsonl'
        later = {'page_kind':'replies','bid':'test','actid':'42','parentId':'parent','total':1,
                 'list':[{'commentId':'child','uid':'02','commentTime':'1735660800789','content':body}]}
        page = {'bid':'test','expected':{'assets':1,'comments':2,'records':1},
                'records':[{'actid':'42','actiTime':'1735660800123','des':'示例🌸','commentCount':2,
                            'itemList':[{'itemid':'6','data':json.dumps({'fid':'7','path':'flower.mp4'})}],
                            'commentList':[{'commentId':'parent','uid':'01','commentTime':'2025-01-01T00:00:00.123456789+08:00',
                                            'content':'留言🎂','replyNum':1}]}]}
        notes.write_text('\n'.join(json.dumps(x,ensure_ascii=False) for x in [later, page, later]), encoding='utf8')
        os.chown(notes, uid, gid)
        notes.chmod(0o600)
        result, applied = tool('migrate','history','--input','/inbox','--instance','demo-history',
                               '--evidence','/inbox/history.jsonl','--out','/reports/history','--apply')
        assert result['linked']['comments'] == 2 and result['duplicates'] == 1
        assert applied['state'] == 'quarantined' and applied['storage_ok']
        migrated = json.loads((root / 'reports/history/manifest.json').read_bytes())['sources'][0]
        assert len(migrated['assets']) == 1 and migrated['records'][0]['date'] == '1735660800123'
        assert any(m['body']==body and m['parent_id']=='parent' for m in migrated['comments'])
        args = ['import', '--input', '/inbox', '--manifest', '/inbox/sample.json']
        first = tool('migrate', *args)
        second = tool('migrate', *args)
        assert len(first) == len(second) == 2
        assert sum(x['objects_copied'] for x in first) == 4
        assert all(x['objects_copied'] == sum(x['added'].values()) == 0 for x in second)
        cid = first[0]['collection']
        route = '/v1/collections/' + cid
        start()
        get('/v1/collections', 401, auth=None)
        assert not get('/v1/collections')['items']
        audit = tool('migrate', 'audit', '--collection', cid)[0]
        assert audit['storage_ok'] and audit['coverage']['comments']['status'] == 'unknown'
        tool('migrate', 'publish', '--collection', cid, '--accept-incomplete')
        get(route + '/records', 404, 'commenter')
        for m in [owner, relative]:
            extra = ['--allow-original'] if m is owner else []
            tool('admin', 'grant', '--member', m['member_id'], '--collection', cid, *extra)
        records = get(route + '/records')['items']
        target = route + '/records/' + records[0]['id']
        links = get(target + '/assets')['items']
        assert [link['position'] for link in links] == [0, 1, 2]
        for link, expected in zip(links, source['assets']):
            original = route + '/assets/' + link['asset_id'] + '/original'
            get(original, 403, 'commenter')
            file = get(original, binary=True)
            assert hashlib.sha256(file).hexdigest() == expected['sha256']
            if len(file) > 100000:
                assert get(original, 206, headers={'Range':'bytes=65520-67500'}, binary=True) == file[65520:67501]
        old = get(target + '/comments')['items']
        reply = next(m for m in old if m['body'] == body)
        assert reply['created_nanos'] == 456789000 and reply['time_offset_min'] == 480
        assert reply['parent_id'] in {m['id'] for m in old}
        msg = {'body': '回复 👩‍👩‍👦‍👦 👍🏾 👨🏻‍💻', 'parent_id': reply['id']}
        key = {'Idempotency-Key':uuid.uuid4().hex}
        one = get(target + '/comments', 201, 'commenter', msg, key)
        start()
        two = get(target + '/comments', 200, 'commenter', msg, key)
        assert one == two and two['body'] == msg['body'] and two['author_name'] == '外婆👵'
        assert len(get(target + '/comments')['items']) == 3
        tool('admin', 'revoke', '--member', relative['member_id'], '--collection', cid)
        get(target + '/comments', 404, 'commenter')
        tool('migrate', 'export', '--collection', cid, '--out', '/reports/restored')
        tool('migrate', 'check', '--input', '/reports/restored', '--manifest', '/reports/restored/manifest.json')
        exported = json.loads((root / 'reports/restored/manifest.json').read_bytes())['sources'][0]
        assert len(exported['comments']) == 4
        assert any(x['body'] == msg['body'] and x['parent_id'] == 'r' for x in exported['comments'])
        tool('migrate', 'unpublish', '--collection', cid)
        get(target, 404)
        print('PASS: ARM64 Docker, persistence, quarantine, imports, emoji, timestamps, replies, idempotency, Range, revoke, export')
    finally:
        compose('down', '--timeout', '5')


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(prefix='family-space-test-') as temp:
        smoke(Path(temp))
