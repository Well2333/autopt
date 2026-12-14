#!/usr/bin/env python3
"""Run from the repository root with Python + PyYAML and a compiled autopt binary.
AUTOPT_SMOKE_BINARY overrides target/release/autopt. Only ephemeral localhost servers are used.
First return HTTP 200 JSON instead of a torrent, then a valid file: failed fetches must
not count as adds or consume the 48h cooldown, and success must use multipart bytes.
"""
import email.parser
import hashlib
import http.server
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
import time
import urllib.parse
import urllib.request
import yaml

INFO = b'd6:lengthi1e4:name1:x12:piece lengthi1e6:pieces20:01234567890123456789e'
TORRENT = b'd4:info' + INFO + b'e'
HASH = hashlib.sha1(INFO).hexdigest()
state = {'bad': True, 'jobs': [], 'add_calls': 0, 'tokens': 0}

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args): pass
    def send(self, value):
        body = value if isinstance(value, bytes) else json.dumps(value).encode()
        self.send_response(200)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def do_GET(self):
        path = urllib.parse.urlsplit(self.path).path
        if path == '/torrent':
            assert 'x-api-key' not in self.headers
            return self.send(b'{"code":"1","message":"expired"}' if state['bad'] else TORRENT)
        if path.endswith('/preferences'):
            return self.send(dict(queueing_enabled=True, max_active_downloads=2, max_active_uploads=2, max_active_torrents=3))
        if path.endswith('/info') and '/torrents/' in path: return self.send(state['jobs'])
        if path.endswith('/info') and '/transfer/' in path:
            return self.send(dict(up_info_speed=0, dl_info_speed=0, up_rate_limit=1000000, dl_rate_limit=100000000))
        if path.endswith('/maindata'): return self.send(dict(server_state=dict(free_space_on_disk=10**13)))
        if path.endswith('/tags'): return self.send([])
        if path.endswith('/version'): return self.send(b'v5.2.0')
        return self.send({})
    def do_POST(self):
        path = urllib.parse.urlsplit(self.path).path
        body = self.rfile.read(int(self.headers.get('Content-Length', '0')))
        if path.endswith('/login'): return self.send(b'Ok.')
        if path == '/api/member/profile':
            return self.send(dict(code='0', data=dict(memberCount=dict(uploaded=10**12, downloaded=1, bonus=10))))
        if path == '/api/torrent/search':
            return self.send(dict(code='0', data=dict(data=[dict(id='41', name='fixture', size=1, createdDate='2026-01-01 00:00:00',
                status=dict(discount='FREE', seeders=10, leechers=100, timesCompleted=1000))])))
        if path == '/api/torrent/genDlToken':
            state['tokens'] += 1
            return self.send(dict(code='0', data=f'http://127.0.0.1:{self.server.server_port}/torrent?sign=fixture'))
        if path.endswith('/torrents/add'):
            state['add_calls'] += 1
            mime = email.parser.BytesParser().parsebytes(('Content-Type: '+self.headers['Content-Type']+'\r\n\r\n').encode()+body)
            parts = {p.get_param('name', header='content-disposition'): p.get_payload(decode=True) for p in mime.walk() if not p.is_multipart()}
            assert 'urls' not in parts and parts['torrents'] == TORRENT
            assert parts['paused'] == b'true' and parts['stopped'] == b'true'
            state['jobs'] = [dict(hash=HASH, name='fixture', size=1, progress=0.0, state='stoppedDL', uploaded=0, ratio=0,
                seeding_time=0, upspeed=0, dlspeed=0, tracker='https://tracker.m-team.cc/announce', comment='41',
                tags=parts['tags'].decode(), save_path='/fixture', num_complete=10, num_incomplete=100, availability=2)]
            return self.send(b'Ok.')
        return self.send(b'')

server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
threading.Thread(target=server.serve_forever, daemon=True).start()
try:
    with tempfile.TemporaryDirectory(prefix='autopt-add-pipeline-') as tmp:
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0)); port = sock.getsockname()[1]
        backend = f'http://127.0.0.1:{server.server_port}'
        annual = '0 0 0 1 1 *'
        cfg = {'global': {'api_token': 'fixture-token', 'update': {'auto_check': False}},
            'site_types': [{'kind': 'mteam', 'api_base': backend, 'include_adult': False,
                'scan_cron': annual, 'deep_scan_cron': '', 'monitor_cron': annual, 'reclaim_cron': annual}],
            'accounts': [{'id': 'test', 'kind': 'mteam', 'api_key': 'fixture-key', 'include_adult': False,
                'auto_tune': False, 'upload_share': 100, 'max_add_per_cycle': 1,
                'upload_rules': {'rules': [{'name': 'free', 'conditions': [{'field': 'is_free', 'op': 'eq', 'value': 'true'}]}]},
                'downloaders': [{'id': 'q', 'kind': 'qbittorrent', 'url': backend, 'preference': 'upload_only', 'file_optimize': 'off'}]}]}
        Path(tmp, 'config.yaml').write_text(yaml.safe_dump(cfg))
        env = os.environ.copy()
        for key in ['MTEAM_API_KEY','QBIT_URL','QBIT_USER','QBIT_PASS','AUTOPT_WEB_DIR']: env.pop(key, None)
        env.update(AUTOPT_DATA_DIR=tmp, AUTOPT_ADDR=f'127.0.0.1:{port}')
        with Path(tmp, 'stdout.log').open('w') as log:
            proc = subprocess.Popen([env.get('AUTOPT_SMOKE_BINARY', './target/release/autopt')], env=env, stdout=log, stderr=log)
            try:
                for _ in range(100):
                    assert proc.poll() is None, 'release failed to start'
                    try:
                        urllib.request.urlopen(f'http://127.0.0.1:{port}/', timeout=1).close(); break
                    except OSError: time.sleep(.1)
                def scan():
                    req = urllib.request.Request(f'http://127.0.0.1:{port}/api/scan/run?account=test', data=b'', headers={'Authorization': 'Bearer fixture-token'})
                    with urllib.request.urlopen(req, timeout=60) as response: return json.load(response)
                # The scheduler scans once on startup. Wait for that failed attempt
                # instead of racing it with a second manual scan.
                for _ in range(300):
                    if '取种失败 [41]' in Path(tmp, 'stdout.log').read_text():
                        break
                    time.sleep(.1)
                else:
                    raise AssertionError('missing startup metainfo rejection')
                assert state['add_calls'] == 0 and state['tokens'] == 1, state
                state['bad'] = False
                second = scan()
                assert second['added'] == 1 and state['add_calls'] == 1 and state['tokens'] == 2, second
                assert len(state['jobs']) == 1 and 'autopt:up' in state['jobs'][0]['tags']
                log.flush(); text = Path(tmp, 'stdout.log').read_text()
                assert text.count('已加种 [41] @ q') == 1
                print('PASS: JSON 200 failed before downloader add; retry not blocked by cooldown; validated torrent uploaded as stopped bytes and hash confirmed; success logged once')
            finally:
                proc.terminate(); proc.wait(timeout=5)
finally:
    server.shutdown(); server.server_close()
