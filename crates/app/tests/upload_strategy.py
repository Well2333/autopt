#!/usr/bin/env python3
"""Exercise the compiled binary against local site/qBit fixtures. No production writes.
AUTOPT_SMOKE_BINARY selects the staged binary; requires Python + PyYAML.
"""
import contextlib
import copy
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

GIB = 1073741824
ANNUAL = '0 0 0 1 1 *'
TRACKER = 'https://tracker.m-team.cc/announce'
LOCK = threading.RLock()
STATE = {}


def metainfo(tid):
    name = str(tid).encode()
    info = b'd6:lengthi1e4:name' + str(len(name)).encode() + b':' + name + b'12:piece lengthi1e6:pieces20:01234567890123456789e'
    return b'd4:info' + info + b'e', hashlib.sha1(info).hexdigest()


def candidate(tid, size=GIB, seeds=5, leeches=80, official=False):
    return dict(id=str(tid), name='fixture-' + str(tid), size=size,
                createdDate='2026-01-01 00:00:00', team=9 if official else 0,
                status=dict(discount='FREE', seeders=seeds, leechers=leeches, timesCompleted=1000))


def holding(tid, *, managed=True, incomplete=False):
    _, h = metainfo(tid)
    return dict(hash=h, name='fixture-' + str(tid), size=GIB, progress=.25 if incomplete else 1,
                state='stalledDL' if incomplete else 'stalledUP', uploaded=0, downloaded=0,
                ratio=0, seeding_time=1000000, upspeed=0, dlspeed=0, completion_on=1,
                added_on=1, tracker=TRACKER, comment=str(tid), num_complete=10,
                num_incomplete=0, availability=0, time_active=1000000,
                tags='autopt, autopt:mteam, autopt:acct:test, autopt:up, dlrate_free' if managed else '')


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def respond(self, value):
        body = value if isinstance(value, bytes) else json.dumps(value).encode()
        self.send_response(200)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        path = urllib.parse.urlsplit(self.path).path
        query = urllib.parse.parse_qs(urllib.parse.urlsplit(self.path).query)
        with LOCK:
            if path == '/torrent':
                return self.respond(b'{}' if STATE.get('bad_metainfo') else metainfo(query['tid'][0])[0])
            machine = path.split('/')[1]
            if path.endswith('/preferences'):
                return self.respond(dict(queueing_enabled=False, max_connec=-1, max_connec_per_torrent=-1))
            if '/torrents/' in path and path.endswith('/info'):
                return self.respond(STATE['jobs'][machine])
            if '/transfer/' in path:
                return self.respond(dict(up_info_speed=0, dl_info_speed=0, up_rate_limit=1000000, dl_rate_limit=100000000))
            if path.endswith('/maindata'):
                return self.respond(dict(server_state=dict(free_space_on_disk=10**13)))
            if path.endswith('/trackers'):
                STATE['queries'][machine] = STATE['queries'].get(machine, 0) + 1
                bad = machine in STATE['broken']
                return self.respond([dict(url=TRACKER, status=4 if bad else 2,
                    msg='Host not found (non-authoritative), try again later' if bad else 'Working')])
            if path.endswith('/tags') or path.endswith('/files'):
                return self.respond([])
            if path.endswith('/version'):
                return self.respond(b'v5.2.0')
            return self.respond({})

    def do_POST(self):
        path = urllib.parse.urlsplit(self.path).path
        body = self.rfile.read(int(self.headers.get('Content-Length', '0')))
        with LOCK:
            if path.endswith('/login'):
                return self.respond(b'Ok.')
            if path == '/api/member/profile':
                return self.respond(dict(code='0', data=dict(memberCount=STATE["profile"])))
            if path == '/api/torrent/search':
                return self.respond(dict(code='0', data=dict(data=STATE['candidates'])))
            if path == '/api/torrent/genDlToken':
                tid = urllib.parse.parse_qs(body.decode())['id'][0]
                STATE['tokens'].append(tid)
                return self.respond(dict(code='0', data=f'http://127.0.0.1:{self.server.server_port}/torrent?tid={tid}'))
            machine = path.split('/')[1]
            if path.endswith('/torrents/add'):
                mime = email.parser.BytesParser().parsebytes(('Content-Type: ' + self.headers['Content-Type'] + '\r\n\r\n').encode() + body)
                parts = {p.get_param('name', header='content-disposition'): p.get_payload(decode=True)
                         for p in mime.walk() if not p.is_multipart()}
                tid = next(c['id'] for c in STATE['candidates'] if metainfo(c['id'])[0] == parts['torrents'])
                job = holding(tid, incomplete=True)
                job.update(tags=parts['tags'].decode(), state='stoppedDL' if parts['stopped'] == b'true' else 'stalledDL')
                STATE['jobs'][machine].append(job)
                STATE['adds'].append((machine, tid))
                return self.respond(b'Ok.')
            form = urllib.parse.parse_qs(body.decode())
            for job in STATE['jobs'].get(machine, []):
                if job['hash'] not in form.get('hashes', [''])[0].split('|'):
                    continue
                tags = set(job['tags'].split(', '))
                markers = set(form.get('tags', [''])[0].split(','))
                if path.endswith('/addTags'):
                    job['tags'] = ', '.join(sorted(tags | markers))
                elif path.endswith('/removeTags'):
                    job['tags'] = ', '.join(sorted(tags - markers))
                elif path.endswith('/stop'):
                    job['state'] = 'stoppedDL'
                    STATE['stops'].append(job['hash'])
                elif path.endswith('/start'):
                    job['state'] = 'downloading'
                    STATE['starts'].append(job['hash'])
            if path.endswith('/delete'):
                STATE['deletes'].extend((machine, h) for h in form.get('hashes', [''])[0].split('|'))
                STATE['jobs'][machine][:] = [t for t in STATE['jobs'][machine] if t['hash'] not in form.get('hashes', [''])[0].split('|')]
            return self.respond(b'')


def reset(candidates, jobs=None, broken=()):
    with LOCK:
        STATE.clear()
        STATE.update(candidates=candidates, jobs=jobs or {'q': []}, broken=set(broken),
                     adds=[], deletes=[], tokens=[], queries={}, stops=[], starts=[],
                     profile=dict(uploaded=10**14, downloaded=1, bonus=10))


def config(backend, downloaders, *, monitor=False, share=100, max_add=1):
    free = {'rules': [{'name': 'free fixture', 'conditions': [{'field': 'is_free', 'op': 'eq', 'value': 'true'}]}]}
    upload = copy.deepcopy(free)
    upload['rules'][0]['conditions'].append({'field': 'leechers', 'op': 'ge', 'value': '1'})
    return {'global': {'api_token': 'fixture', 'update': {'auto_check': False}, 'refresh': {'t1_secs': 1}},
        'site_types': [{'kind': 'mteam', 'api_base': backend, 'scan_cron': ANNUAL, 'deep_scan_cron': '',
                       'monitor_cron': '*/2 * * * * *' if monitor else ANNUAL, 'reclaim_cron': ANNUAL}],
        'accounts': [{'id': 'test', 'kind': 'mteam', 'api_key': 'fixture', 'auto_tune': False,
                      'include_adult': False, 'upload_share': share, 'max_add_per_cycle': max_add,
                      'upload_rules': upload, 'bonus_rules': free,
                      'downloaders': [dict(id=name, kind='qbittorrent', url=backend + '/' + name,
                          preference=preference, file_optimize='off', prune_out_of_slot_regulars=False,
                          bonus_min_gain_hourly=0, max_managed_torrents=0) for name, preference in downloaders]}]}


@contextlib.contextmanager
def app(tmp, cfg):
    Path(tmp, 'config.yaml').write_text(yaml.safe_dump(cfg))
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    env = os.environ.copy()
    for key in ['MTEAM_API_KEY', 'QBIT_URL', 'QBIT_USER', 'QBIT_PASS', 'AUTOPT_WEB_DIR']:
        env.pop(key, None)
    env.update(AUTOPT_DATA_DIR=tmp, AUTOPT_ADDR=f'127.0.0.1:{port}')
    with Path(tmp, 'stdout.log').open('a') as log:
        proc = subprocess.Popen([env.get('AUTOPT_SMOKE_BINARY', './target/debug/autopt')], env=env, stdout=log, stderr=log)
        def request(path, post=False):
            req = urllib.request.Request(f'http://127.0.0.1:{port}' + path, data=b'' if post else None,
                                         headers={'Authorization': 'Bearer fixture'})
            return json.load(urllib.request.urlopen(req, timeout=30))
        try:
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline:
                assert proc.poll() is None, Path(tmp, 'stdout.log').read_text()
                try:
                    request('/api/health')
                    break
                except OSError:
                    time.sleep(.1)
            else:
                raise AssertionError('app startup timeout')
            yield request
        finally:
            proc.terminate()
            proc.wait(timeout=10)


def run():
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    backend = f'http://127.0.0.1:{server.server_port}'
    try:
        for ratio in (9.58, 10.05):
            # Two half-price jobs, each 0.3 GiB left. At 10.05 a single job fits
            # against D=200 GiB but jointly the projection falls below ten.
            x, y, free, manual = [holding(i, incomplete=True) for i in range(70, 74)]
            for job in (x, y, manual):
                job.update(progress=.7, tags=job['tags'].replace('dlrate_free', 'dlrate_half'))
            manual.update(state='stoppedDL', progress=.99)
            reset([], {'a': [x, free, manual], 'b': [y]})
            STATE['profile'].update(uploaded=int(200 * GIB * ratio), downloaded=200 * GIB)
            cfg = config(backend, [('a', 'balanced'), ('b', 'balanced')], monitor=True)
            cfg['accounts'][0].update(allow_paid_download=True, paid_min_ratio=10)
            with tempfile.TemporaryDirectory(prefix='autopt-ratio-') as tmp:
                with app(tmp, cfg) as request:
                    wait_for(lambda: len(STATE['stops']) == 2)
                    assert set(STATE['stops']) == {x['hash'], y['hash']}
                    assert not STATE['starts'] and not STATE['deletes']
                    assert all('autopt:throttled' in job['tags'] for job in (x, y, manual))
                    assert 'autopt:queue-held' not in manual['tags']
                    STATE['profile']['uploaded'] = 2200 * GIB
                    request('/api/scan/run?account=test', True)
                    wait_for(lambda: len(STATE['starts']) >= 2)
                    assert set(STATE['starts']) == {x['hash'], y['hash']}
                    assert manual['state'] == 'stoppedDL'
        print('PASS: hard floor, joint projection, controlled recovery and manual pause isolation')

        jobs = [holding(i) for i in range(80, 84)]
        for job in jobs:
            job.update(added_on=int(time.time())-7200, downloaded=8*GIB, size=8*GIB)
        reset([candidate(90)], {'q': jobs})
        with tempfile.TemporaryDirectory(prefix='autopt-upload-budget-') as tmp:
            with app(tmp, config(backend, [('q', 'upload_only')])) as request:
                assert request('/api/scan/run?account=test', True)['added'] == 0
                assert not STATE['tokens'] and not STATE['adds']
        print('PASS: low-yield free downloads consume the rolling budget before fetching')

        reset([candidate(1, 190 * GIB, leeches=1, official=True), candidate(2)])
        with tempfile.TemporaryDirectory(prefix='autopt-upload-ranking-') as tmp:
            with app(tmp, config(backend, [('q', 'upload_only')])) as request:
                wait_for(lambda: len(STATE['adds']) == 1)
                assert STATE['adds'] == [('q', '2')], STATE['adds']
        print('PASS: upload-only selects demand over cold official bonus value')

        reset([candidate(i, 21 * GIB, seeds=1, leeches=200) for i in range(10, 14)] + [candidate(14, leeches=1)])
        with tempfile.TemporaryDirectory(prefix='autopt-upload-fallback-') as tmp:
            with app(tmp, config(backend, [('q', 'upload_only')])) as request:
                wait_for(lambda: len(STATE['adds']) == 1)
                assert STATE['adds'] == [('q', '14')] and STATE['tokens'] == ['14'], STATE
        print('PASS: local rejects do not hide later viable candidates or consume download tokens')

        reset([candidate(i) for i in range(50, 55)])
        STATE['bad_metainfo'] = True
        with tempfile.TemporaryDirectory(prefix='autopt-upload-fetch-cap-') as tmp:
            with app(tmp, config(backend, [('q', 'upload_only')])) as request:
                wait_for(lambda: len(STATE['tokens']) == 2)
                time.sleep(.2)
                assert not STATE['adds'] and len(STATE['tokens']) == 2
        print('PASS: failed metainfo fetches remain bounded despite the full local fallback pool')

        reset([candidate(20, 30 * GIB, leeches=0, official=True), candidate(21)],
              {'bad': [holding(30, incomplete=True), holding(31), holding(32, managed=False)], 'good': []}, ['bad'])
        with tempfile.TemporaryDirectory(prefix='autopt-upload-outage-') as tmp:
            now = int(time.time())
            records = [[['test', 'bad', t['hash']], dict(first_seen=now-200000, last_seen=now-60,
                        last_useful=now-200000, idle_observed=200000, uploaded=0, serving=True, added_at=1)]
                       for t in STATE['jobs']['bad'] if t['tags']]
            Path(tmp, 'upload-lifecycle.json').write_text(json.dumps(records))
            cfg = config(backend, [('bad', 'upload_only'), ('good', 'bonus_only')], monitor=True, share=50, max_add=2)
            with app(tmp, cfg) as request:
                wait_for(lambda: len(STATE['adds']) == 1)
                assert STATE['adds'] == [('good', '20')], STATE['adds']
                deadline = time.monotonic() + 15
                while time.monotonic() < deadline:
                    time.sleep(.2)
                    if json.loads(Path(tmp, 'upload-lifecycle.json').read_text()) == []:
                        break
                else:
                    raise AssertionError('outage clocks were not cleared')
                assert not STATE['deletes'], STATE['deletes']
                dash = request('/api/dashboard')
                bad = next(d for d in dash['accounts'][0]['downloaders'] if d['id'] == 'bad')
                assert bad['tracker_health']['status'] == 'dns_error'
            # Recovery and restart retain the cleared clocks: old hard deadlines cannot delete immediately.
            STATE['broken'].clear()
            with app(tmp, cfg) as request:
                deadline = time.monotonic() + 15
                while time.monotonic() < deadline:
                    time.sleep(.2)
                    if json.loads(Path(tmp, 'upload-lifecycle.json').read_text()):
                        break
                else:
                    raise AssertionError('healthy monitoring did not resume')
                assert not STATE['deletes'], STATE['deletes']
                dash = request('/api/dashboard')
                bad = next(d for d in dash['accounts'][0]['downloaders'] if d['id'] == 'bad')
                assert bad['tracker_health']['status'] == 'working'
        print('PASS: DNS outage blocks affected host, healthy host adds, no expired-clock deletes; recovery/restart starts fresh observation')
    finally:
        server.shutdown()
        server.server_close()


def wait_for(condition):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        with LOCK:
            if condition():
                return
        time.sleep(.1)
    raise AssertionError('fixture condition timeout')


if __name__ == '__main__':
    run()
