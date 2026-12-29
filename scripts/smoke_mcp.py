"""Exercise the real RMCP stdio transport; optional read-only broker smoke test.

python scripts/smoke_mcp.py [--exe target/release/controlexpert-com-mcp.exe] [--live]
--live creates only the UDE broker and reads InterfaceVersion. It never opens
an application/project, writes to a project, connects to a PLC, or downloads.
--live --session also starts an empty headless application and checks that
policy-blocked operations are rejected before reaching COM.
"""
import argparse
import base64
import json
import os
from pathlib import Path
import queue
import re
import subprocess
import sys
import tempfile
import threading
import time


SMOKE_XEF = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<FEFExchangeFile>
  <fileHeader company="Schneider Automation" product="Control Expert V15.1" dateTime="date_and_time#2026-12-01-00:00:00" content="Project source file" DTDVersion="41"></fileHeader>
  <contentHeader name="SmokeProject" version="0.0.1"></contentHeader>
  <logicConf>
    <resource resName="BMXP342020" resIdent="BMX P34 2020">
      <taskDesc task="MAST" taskType="cyclic" valueType="0" maxExecTime="250">
        <sectionDesc name="Main" FMId="00000001"></sectionDesc>
      </taskDesc>
    </resource>
  </logicConf>
  <dataBlock>
    <variables name="RunCmd" typeName="BOOL"></variables>
    <variables name="PumpOut" typeName="BOOL"></variables>
  </dataBlock>
  <program>
    <identProgram name="Main" type="section" task="MAST"></identProgram>
    <STSource>IF RunCmd THEN
  PumpOut := TRUE;
ELSE
  PumpOut := FALSE;
END_IF;
</STSource>
  </program>
  <IOScreen version="V1.0">
    <screen name="SmokeScreen" screenX="320" screenY="200" BKColor="15790320" valScreen="1">
      <object objectID="9" description="20 30 140 80 0|Run|">
        <varPilot name="RunCmd" typeName="BOOL" description="toggle"></varPilot>
      </object>
    </screen>
  </IOScreen>
</FEFExchangeFile>
"""


def rmcp_version():
    """Version pinned in Cargo.toml, the single source for the SDK version."""
    manifest = (Path(__file__).resolve().parent.parent / 'Cargo.toml').read_text(encoding='utf-8')
    return re.search(r'rmcp = \{ version = "=([\d.]+)"', manifest).group(1)


def _finish_child(proc, t_out, t_err, err_buf, label, wait_timeout=30, kill_on_timeout=True):
    try:
        proc.stdin.close()
    except OSError:
        pass
    try:
        proc.wait(timeout=wait_timeout)
    except subprocess.TimeoutExpired as exc:
        if kill_on_timeout:
            proc.kill()
            proc.wait(timeout=5)
            t_out.join(timeout=1)
            t_err.join(timeout=1)
            raise RuntimeError(
                f'{label} timed out on shutdown (PID {proc.pid}); process killed.\n'
                + ''.join(err_buf)
            ) from exc
        raise RuntimeError(
            f'Shutdown is still pending (PID {proc.pid}). The process is not killed: COM may still be running.\n'
            + ''.join(err_buf)
        ) from exc
    t_out.join(timeout=1)
    t_err.join(timeout=1)
    if proc.returncode:
        raise RuntimeError(f'{label} exit {proc.returncode}: ' + ''.join(err_buf))


def list_profile_tools(exe, profile, env, protocol, timeout):
    proc = subprocess.Popen(
        [str(exe), '--ce-version', '15.1', '--profile', profile],
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding='utf-8',
    )
    q = queue.Queue()
    err = []

    def read_out():
        for line in proc.stdout:
            try:
                q.put(json.loads(line))
            except ValueError:
                q.put(RuntimeError('Non-JSON stdout: ' + line))
        q.put(RuntimeError('Server closed stdout'))

    t_out = threading.Thread(target=read_out, daemon=True)
    t_err = threading.Thread(target=lambda: err.extend(proc.stderr), daemon=True)
    t_out.start()
    t_err.start()

    def send_msg(msg):
        proc.stdin.write(json.dumps(msg) + '\n')
        proc.stdin.flush()

    def recv_id(ident):
        deadline = time.monotonic() + min(timeout, 30)
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(f'Timed out waiting for response {ident} in --profile {profile}')
            item = q.get(timeout=remaining)
            if isinstance(item, Exception):
                raise item
            if item.get('id') == ident:
                assert 'error' not in item, item
                return item['result']

    try:
        send_msg({
            'jsonrpc': '2.0',
            'id': 1,
            'method': 'initialize',
            'params': {
                'protocolVersion': protocol,
                'capabilities': {},
                'clientInfo': {'name': 'controlexpert-smoke-profile', 'version': '1.0'},
            },
        })
        recv_id(1)
        send_msg({'jsonrpc': '2.0', 'method': 'notifications/initialized', 'params': {}})
        send_msg({'jsonrpc': '2.0', 'id': 2, 'method': 'tools/list', 'params': {}})
        tools = recv_id(2)['tools']
        return {tool['name'] for tool in tools}
    finally:
        _finish_child(proc, t_out, t_err, err, f'--profile {profile} server', wait_timeout=30, kill_on_timeout=True)


def fetch_session_ce_info(exe, env, protocol, timeout, extra_args=('--ce-version', 'auto')):
    label = ' '.join(extra_args) if extra_args else 'zero-arg default'
    proc = subprocess.Popen(
        [str(exe), *extra_args],
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding='utf-8',
    )
    q = queue.Queue()
    err = []

    def read_out():
        for line in proc.stdout:
            try:
                q.put(json.loads(line))
            except ValueError:
                q.put(RuntimeError('Non-JSON stdout: ' + line))
        q.put(RuntimeError('Server closed stdout'))

    t_out = threading.Thread(target=read_out, daemon=True)
    t_err = threading.Thread(target=lambda: err.extend(proc.stderr), daemon=True)
    t_out.start()
    t_err.start()

    def send_msg(msg):
        proc.stdin.write(json.dumps(msg) + '\n')
        proc.stdin.flush()

    def recv_id(ident):
        deadline = time.monotonic() + min(timeout, 30)
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(f'Timed out waiting for response {ident} in {label}')
            item = q.get(timeout=remaining)
            if isinstance(item, Exception):
                raise item
            if item.get('id') == ident:
                assert 'error' not in item, item
                return item['result']

    try:
        send_msg({
            'jsonrpc': '2.0',
            'id': 1,
            'method': 'initialize',
            'params': {
                'protocolVersion': protocol,
                'capabilities': {},
                'clientInfo': {'name': 'controlexpert-smoke-auto', 'version': '1.0'},
            },
        })
        recv_id(1)
        send_msg({'jsonrpc': '2.0', 'method': 'notifications/initialized', 'params': {}})
        send_msg({'jsonrpc': '2.0', 'id': 2, 'method': 'tools/call', 'params': {'name': 'ce_info', 'arguments': {}}})
        res = recv_id(2)
        assert not res.get('isError'), res
        value = res.get('structuredContent')
        assert value is not None, res
        return value
    finally:
        _finish_child(proc, t_out, t_err, err, f'{label} server', wait_timeout=30, kill_on_timeout=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, default=Path(__file__).resolve().parents[1] / 'target/debug/controlexpert-com-mcp.exe')
    parser.add_argument('--live', action='store_true')
    parser.add_argument('--session', action='store_true', help='Also starts an application without opening or modifying projects; requires --live')
    parser.add_argument('--viewer', action='store_true', help='With --live --session, opens the read-only viewer of the empty session on request')
    parser.add_argument('--protocol', default='2025-11-25')
    parser.add_argument('--request-timeout', type=float, default=300, help='Client wait; does not cancel COM')
    parser.add_argument('--shutdown-timeout', type=float, default=300, help='Wait for the orderly shutdown; killed on timeout only when not --live')
    parser.add_argument('--eof-cleanup', action='store_true', help='With --live, keeps a broker reference to verify that closing stdin releases it')
    args = parser.parse_args()
    if args.session and not args.live:
        parser.error('--session requires --live')
    if args.viewer and not (args.live and args.session):
        parser.error('--viewer requires --live --session')
    if args.eof_cleanup and not args.live:
        parser.error('--eof-cleanup requires --live')
    if args.request_timeout <= 0 or args.shutdown_timeout <= 0:
        parser.error('Timeouts must be positive')
    locked = ['CE_MCP_ALLOW_BUILD', 'CE_MCP_ALLOW_PLC_CONNECTION', 'CE_MCP_ALLOW_PLC_WRITE', 'CE_MCP_ALLOW_SECURITY_ADMIN', 'CE_MCP_ALLOW_PRIVATE_APIS']
    policy_env = dict(os.environ, **{name: '0' for name in locked})
    process = subprocess.Popen([str(args.exe.resolve()), '--ce-version', '15.1'], env=policy_env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                               stderr=subprocess.PIPE, text=True, encoding='utf-8')
    messages = queue.Queue()
    stderr = []

    def read_stdout():
        for line in process.stdout:
            try:
                messages.put(json.loads(line))
            except ValueError:
                messages.put(RuntimeError('Non-JSON stdout: ' + line))
        messages.put(RuntimeError('Server closed stdout'))

    stdout_reader = threading.Thread(target=read_stdout, daemon=True)
    stderr_reader = threading.Thread(target=lambda: stderr.extend(process.stderr), daemon=True)
    stdout_reader.start()
    stderr_reader.start()
    request_id = 0
    checks = []
    buffered = {}
    ready = False
    reset_done = False

    def begin(method, params, notification=False):
        nonlocal request_id
        request_id += 1
        msg = {'jsonrpc': '2.0', 'method': method, 'params': params}
        if not notification:
            msg['id'] = request_id
        process.stdin.write(json.dumps(msg) + '\n')
        process.stdin.flush()
        if notification:
            return None
        return request_id

    def receive(ident):
        deadline = time.monotonic() + args.request_timeout
        while True:
            response = buffered.pop(ident, None)
            if response is None:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError('The MCP response is still pending; this does not cancel the COM call.')
                response = messages.get(timeout=remaining)
            if isinstance(response, Exception):
                raise response
            if response.get('id') == ident:
                assert 'error' not in response, response
                return response['result']
            if 'id' in response:
                buffered[response['id']] = response

    def send(method, params, notification=False):
        ident = begin(method, params, notification)
        return None if notification else receive(ident)

    def call(name, arguments=None, error=False):
        response = send('tools/call', {'name': name, 'arguments': arguments or {}})
        assert bool(response.get('isError')) == error, response
        if error:
            return response
        value = response.get('structuredContent')
        assert value is not None, response
        return value

    try:
        initialized = send('initialize', {'protocolVersion': args.protocol, 'capabilities': {}, 'clientInfo': {'name': 'controlexpert-smoke', 'version': '1.0'}})
        assert initialized['serverInfo']['name'] == 'controlexpert-com-mcp'
        send('notifications/initialized', {}, notification=True)
        ready = True
        tools = send('tools/list', {})['tools']
        names = {tool['name'] for tool in tools}
        assert len(names) == 44 and {
            'ce_screens_export', 'ce_screens_import', 'ce_screens_inspect', 'ce_screens_render',
            'ce_session_start', 'ce_viewer_open', 'ce_api_call', 'ce_catalog_list', 'ce_probe', 'ce_runtime_status',
            'ce_project_info', 'ce_project_export_xef', 'ce_project_analyze', 'ce_project_check', 'ce_project_save',
            'ce_xef_overview', 'ce_xef_variables', 'ce_xef_sections', 'ce_xef_validate', 'ce_xef_xsd_validate',
            'ce_xef_batch', 'ce_xef_diff', 'ce_xef_doc_export'
        } <= names, names
        resources = send('resources/list', {})['resources']
        assert len(resources) == 3
        guide = send('resources/read', {'uri': 'ce://guide/offline-xef'})
        assert 'ce_xef_overview' in guide['contents'][0]['text']
        prompts = send('prompts/list', {})['prompts']
        assert len(prompts) == 5
        prompt = send('prompts/get', {'name': 'audit_plc_project', 'arguments': {'path': 'C:\\proj\\Plant.xef'}})
        assert 'ce_xef_validate' in prompt['messages'][0]['content']['text']
        lint_snip = call('ce_xef_st_lint', {'code': 'IF x THEN\n  y := 1;\nEND_IF;'})
        assert lint_snip['result']['errors'] == 0, lint_snip
        checks.append('44 tools, 3 MCP resources, 5 MCP prompts and offline ST lint')
        info = call('ce_info')
        assert info['sdk'] == f'RMCP {rmcp_version()}' and info['selected_version'] == '15.1', info
        assert info['profile'] == 'full' and info['exposed_tools'] == 44, info
        assert info['catalog']['functions_and_accessors'] == 1277
        assert 'Schneider' in info['disclaimer']
        for capability in ['allow_build', 'allow_plc_connection', 'allow_plc_write', 'allow_security_admin', 'allow_private_apis']:
            assert info['execution_policy'][capability] is False, info['execution_policy']
        assert info['execution_policy']['headless_start_required'] is True
        checks.append('initialize, discovery and RMCP version metadata')
        status = call('ce_runtime_status')
        assert status['accepting_requests'] and status['worker_running']
        assert status['queued_operations'] == 0 and status['active_operation'] is None, status
        assert info['lifecycle']['graceful_sta_shutdown'] is True
        assert info['lifecycle']['application_gate'] is True
        assert status['application_ready'] is False
        checks.append('runtime status without COM roundtrip and lifecycle metadata')
        exe_path = args.exe.resolve()
        offline_names = list_profile_tools(exe_path, 'offline', policy_env, args.protocol, args.request_timeout)
        assert len(offline_names) == 27, offline_names
        assert 'ce_session_start' not in offline_names and 'ce_api_call' not in offline_names, offline_names
        assert {'ce_xef_xsd_validate', 'ce_xef_overview'} <= offline_names, offline_names
        compact_names = list_profile_tools(exe_path, 'compact', policy_env, args.protocol, args.request_timeout)
        assert len(compact_names) == 18, compact_names
        assert 'ce_xef_xsd_validate' in compact_names, compact_names
        checks.append('offline (27 tools) and compact (18 tools) profiles')
        doctor = subprocess.run([str(exe_path), '--ce-version', '15.1', '--doctor', '--json'], env=policy_env,
                                capture_output=True, text=True, encoding='utf-8', timeout=30)
        assert doctor.returncode in (0, 1), (doctor.returncode, doctor.stderr)
        doctor_report = json.loads(doctor.stdout)
        assert doctor_report.get('offline_ready') is True, doctor_report
        for key in ('catalog', 'installation', 'discovered_installations'):
            assert key in doctor_report, doctor_report
        assert isinstance(doctor_report['discovered_installations'], list), doctor_report
        checks.append('--doctor --json reports offline_ready, catalog, installation and discovered_installations')
        default_info = fetch_session_ce_info(exe_path, policy_env, args.protocol, args.request_timeout, extra_args=())
        assert default_info.get('profile') == 'full' and default_info.get('exposed_tools') == 44, default_info
        assert isinstance(default_info.get('supported_versions'), list) and '15.1' in default_info['supported_versions'], default_info
        assert default_info.get('selected_version') in default_info['supported_versions'], default_info
        auto_info = fetch_session_ce_info(exe_path, policy_env, args.protocol, args.request_timeout, extra_args=('--ce-version', 'auto'))
        assert isinstance(auto_info.get('supported_versions'), list) and '15.1' in auto_info['supported_versions'], auto_info
        assert auto_info.get('selected_version') in auto_info['supported_versions'], auto_info
        auto_doctor = subprocess.run([str(exe_path), '--ce-version', 'auto', '--doctor', '--json'], env=policy_env,
                                     capture_output=True, text=True, encoding='utf-8', timeout=30)
        assert auto_doctor.returncode in (0, 1), (auto_doctor.returncode, auto_doctor.stderr)
        auto_doctor_report = json.loads(auto_doctor.stdout)
        assert auto_doctor_report.get('offline_ready') is True, auto_doctor_report
        assert isinstance(auto_doctor_report.get('supported_versions'), list) and '15.1' in auto_doctor_report['supported_versions'], auto_doctor_report
        assert auto_doctor_report.get('ce_profile') in auto_doctor_report['supported_versions'], auto_doctor_report
        checks.append('zero-arg default and --ce-version auto start cleanly (ce_info + --doctor --json)')
        temp_xef = None
        try:
            with tempfile.NamedTemporaryFile(mode='w', suffix='.xef', encoding='utf-8', delete=False) as tf:
                tf.write(SMOKE_XEF)
                temp_xef = Path(tf.name)
            temp_xef_abs = str(temp_xef.resolve())
            sarif_run = subprocess.run([str(exe_path), 'check', temp_xef_abs, '--format', 'sarif'], env=policy_env,
                                       capture_output=True, text=True, encoding='utf-8', timeout=30)
            assert sarif_run.returncode == 0, (sarif_run.returncode, sarif_run.stdout, sarif_run.stderr)
            sarif = json.loads(sarif_run.stdout)
            assert sarif.get('version') == '2.1.0', sarif
            bench_run = subprocess.run([str(exe_path), '--bench', temp_xef_abs, '--json'], env=policy_env,
                                       capture_output=True, text=True, encoding='utf-8', timeout=30)
            assert bench_run.returncode == 0, (bench_run.returncode, bench_run.stdout, bench_run.stderr)
            bench = json.loads(bench_run.stdout)
            assert bench['timings_ms']['warm_cache_hit'] is True, bench
            batch_res = call('ce_xef_batch', {
                'path': temp_xef_abs,
                'dry_run': True,
                'steps': [{
                    'step': 'variables',
                    'operations': [{'op': 'add', 'name': 'SmokeBatchVar', 'type_name': 'INT'}],
                }],
            })
            assert batch_res.get('dry_run') is True and batch_res.get('written') is False, batch_res
            assert batch_res.get('validation_ok') is True and len(batch_res.get('changes', [])) == 1, batch_res
            assert temp_xef.read_text(encoding='utf-8') == SMOKE_XEF
            render_resp = send('tools/call', {
                'name': 'ce_screens_render',
                'arguments': {
                    'path': temp_xef_abs,
                    'screen': 'SmokeScreen',
                    'include_image': True,
                },
            })
            assert not render_resp.get('isError'), render_resp
            render_meta = render_resp.get('structuredContent')
            assert render_meta is not None and render_meta.get('screen') == 'SmokeScreen', render_resp
            image_blocks = [c for c in render_resp.get('content', []) if c.get('type') == 'image']
            assert len(image_blocks) == 1 and image_blocks[0].get('mimeType') == 'image/png', render_resp
            png_bytes = base64.b64decode(image_blocks[0]['data'])
            assert png_bytes.startswith(b'\x89PNG\r\n\x1a\n') and len(png_bytes) > 64
        finally:
            if temp_xef is not None:
                temp_xef.unlink(missing_ok=True)
        checks.append('CLI check --format sarif, --bench --json, ce_xef_batch (dry_run) and ce_screens_render (PNG)')
        rejected=subprocess.run([str(exe_path),'--ce-version','15.2'],capture_output=True,text=True,encoding='utf-8',timeout=5)
        assert rejected.returncode != 0 and not rejected.stdout and 'unsupported_version' in rejected.stderr
        checks.append('unsupported Control Expert versions fail before serving MCP')
        first = call('ce_api_search', {'query': 'BuildAll', 'interface': 'UnityProServer.IProject', 'limit': 1})
        assert first['total'] > 0 and len(first['items']) == 1
        described = call('ce_api_describe', {'id': first['items'][0]['id']})
        assert described['contract']['io']['return']['type'] == 'void'
        assert described['execution_policy']['restriction'] == 'build'
        assert described['execution_policy']['enabled'] is False
        analyze = call('ce_api_describe', {'id': 'UnityProServer.IProject.Analyze:method'})
        assert analyze['execution_policy']['restriction'] is None
        expected = {'UnityProServer.IApplication.TargetConnectionOpen:method': 'plc_connection',
                    'UnityProServer.IApplication.TargetSendCommand:method': 'plc_write',
                    'UnitySecurityServer.IUBServ.UBSDeleteUser:method': 'security_admin',
                    'APPLICATIONFORUNITTESTLib.IUnitTest.RunTest:method': 'private_api',
                    'PSExeLib.IHealthServerGenMulti.KillProcess:method': 'process_termination'}
        for api_id, restriction in expected.items():
            assert call('ce_api_describe', {'id': api_id})['execution_policy']['restriction'] == restriction, api_id
        checks.append('execution policy published per contract')
        assert call('ce_catalog_list', {'section': 'libraries', 'limit': 100})['total'] == 17
        call('ce_catalog_list', {'section': 'bibliotecas'}, error=True)
        assert len(call('ce_enum_describe', {'id': 'UnityProServer.epsrLanguage'})['values']) > 0
        assert call('ce_interface_describe', {'id': 'PSRDtmLib.IProject3'})['name'] == 'IProject3'
        checks.append('catalog search, pagination, contracts, interfaces and enums')
        call('ce_api_call', {'handle': 'invalid', 'api_id': 'UnityProServer.IVariables.Add:method'}, error=True)
        call('ce_api_describe', {'id': 'not-an-api'}, error=True)
        call('ce_api_search', {'limit': 101}, error=True)
        call('ce_api_search', {'unknown_field': True}, error=True)
        call('ce_api_call', {'handle': 'invalid', 'api_id': 'UnityProServer.IProject.BuildAll:method'}, error=True)
        if sys.platform == 'win32':
            blocked = call('ce_api_call', {'handle': 'invalid', 'api_id': 'UnityProServer.IApplication.Version:get'}, error=True)
            assert blocked['structuredContent']['error']['code'] == 'application_not_ready', blocked
            blocked = call('ce_object_create', {'class_id': 'UnityProServer.Application'}, error=True)
            assert blocked['structuredContent']['error']['code'] == 'application_not_ready', blocked
            blocked = call('ce_object_query', {'handle': 'invalid', 'interface': 'UnityProServer.IApplication'}, error=True)
            assert blocked['structuredContent']['error']['code'] == 'application_not_ready', blocked
            checks.append('business calls, object creation and queries blocked before application startup')
        call('ce_api_call', {'handle': 'invalid', 'api_id': 'UnityProServer.DIApplicationEvents.AfterSave:method',
                             'arguments': {'VarSignature': 0}}, error=True)
        assert call('ce_objects')['objects'] == []
        checks.append('in-band errors, unknown fields, required arguments, events and invalid handles')
        live_result = None
        if args.live:
            probe = call('ce_probe')
            assert probe['compatible'] is True, probe
            assert probe['application_activation_tested'] is False and probe['compatibility_scope'], probe
            broker = call('ce_object_create', {'class_id': 'UnityProBroker.PServerBroker'})
            handle = broker['$object']
            try:
                version = call('ce_api_call', {'handle': handle, 'api_id': 'UnityProBroker.IPServerBroker.InterfaceVersion:get'})
                assert isinstance(version['return'], int), version
                live_result = {'installation': probe['installed_version'], 'broker_interface_version': version['return']}
            finally:
                call('ce_object_release', {'handle': handle})
            assert call('ce_runtime_status')['application_ready'] is False
            assert call('ce_objects')['objects'] == []
            checks.append('installed 15.1 version, live UDE broker activation, property read and release')
            if args.session:
                opening = begin('tools/call', {'name': 'ce_session_start', 'arguments': {}})
                live_result['opening_status'] = call('ce_runtime_status')
                opened = receive(opening)
                assert not opened.get('isError'), opened
                session=opened['structuredContent']
                assert session['headless'] is True
                assert call('ce_runtime_status')['application_ready'] is True
                for interface in ['IProject', 'IProject2']:
                    for method in ['Build', 'BuildAll']:
                        # Deliberately use the application handle: policy must
                        # reject before QueryInterface, without any real build.
                        blocked = call('ce_api_call', {'handle': session['application']['$object'], 'api_id': f'UnityProServer.{interface}.{method}:method'}, error=True)
                        assert blocked['structuredContent']['error']['code'] == 'operation_blocked', blocked
                app = session['application']['$object']
                # Rejected before COM: no connection is attempted and no object is created.
                blocked = call('ce_api_call', {'handle': app, 'api_id': 'UnityProServer.IApplication.TargetConnectionOpen:method',
                                               'arguments': {'target': 'psrConnectToPlc', 'BstrNameReservation': 'smoke', 'ConnectionMode': 'psrConnectionModePrimary', 'pProject': None}}, error=True)
                assert blocked['structuredContent']['error']['details']['reason'] == 'plc_connection_disabled', blocked
                blocked = call('ce_object_query', {'handle': app, 'interface': 'UnitySecurityServer.ISecurity'}, error=True)
                assert blocked['structuredContent']['error']['details']['reason'] == 'security_admin_disabled', blocked
                blocked = call('ce_object_create', {'class_id': 'UnitySecurityServer.Security'}, error=True)
                assert blocked['structuredContent']['error']['code'] == 'operation_blocked', blocked
                checks.append('PLC connections, security queries and restricted coclasses blocked before COM')
                assert set(session['timings_ms']) == {'broker_activation', 'application_open_or_create', 'total'}, session
                assert all(isinstance(value, int) and value >= 0 for value in session['timings_ms'].values()), session
                live_result['timings_ms']=session['timings_ms']
                app=session['application']['$object']
                version=call('ce_api_call',{'handle':app,'api_id':'UnityProServer.IApplication.Version:get'})
                project_open=call('ce_api_call',{'handle':app,'api_id':'UnityProServer.IApplication.IsProjectOpen:get'})
                live_result['application_version']=version['return']
                live_result['project_open']=project_open['return']
                assert call('ce_api_call', {'handle': app, 'api_id': 'UnityProServer.IApplication.IsVisible:get'})['return'] == 0
                for mode in [1, 'psrHmiReadWrite']:
                    blocked = call('ce_api_call', {'handle': app, 'api_id': 'UnityProServer.IApplication.DisplayStart:method', 'arguments': {'OptionReadWrite': mode, 'comandLine': ''}}, error=True)
                    assert blocked['structuredContent']['error']['details']['reason'] == 'read_only_viewer_required', blocked
                if args.viewer:
                    viewer = call('ce_viewer_open', {'handle': app})
                    assert viewer['viewer_mode'] == 'read_only' and viewer['same_session'] is True, viewer
                    assert viewer['application']['$object'] == app, viewer
                    assert call('ce_api_call', {'handle': app, 'api_id': 'UnityProServer.IApplication.IsVisible:get'})['return'] != 0
                    assert call('ce_api_call', {'handle': app, 'api_id': 'UnityProServer.IApplication.Version:get'})['return'] == version['return']
                    live_result['viewer'] = viewer
                    checks.append('explicit read-only viewer on same application, editable viewers blocked, COM still responsive')
                call('ce_object_release',{'handle':app})
                call('ce_object_release',{'handle':session['broker']['$object']})
                assert call('ce_runtime_status')['application_ready'] is False
                assert call('ce_objects')['application_ready'] is False
                checks.append('application session creation, version property, project state read and reference release')
        if args.eof_cleanup:
            call('ce_object_create', {'class_id': 'UnityProBroker.PServerBroker'})
        else:
            assert call('ce_reset')['released_objects'] == 0
            reset_done = True
    finally:
        failing = sys.exc_info()[0] is not None
        if ready and not reset_done and (failing or not args.eof_cleanup) and process.poll() is None:
            try:
                call('ce_reset')
            except Exception as exc:
                stderr.append(f'Could not confirm ce_reset: {exc}\n')
        wait_secs = min(args.shutdown_timeout, 15) if (failing and not args.live) else args.shutdown_timeout
        _finish_child(
            process,
            stdout_reader,
            stderr_reader,
            stderr,
            'Server',
            wait_timeout=wait_secs,
            kill_on_timeout=not args.live,
        )
    events=[]
    for line in stderr:
        try: events.append(json.loads(line))
        except ValueError: pass
    stopped=next(event for event in events if event.get('event') == 'com_worker_stopped')
    assert stopped['details']['references_released'] is True, events
    assert any(event.get('event') == 'runtime_shutdown_finished' for event in events), events
    if args.eof_cleanup:
        assert stopped['details']['released_objects'] == 1, stopped
        checks.append('EOF releases an intentionally retained live COM reference')
    checks.append('EOF joins COM worker and confirms ordered shutdown on stderr')
    print(json.dumps({'ok': True, 'protocol': initialized['protocolVersion'], 'tools': len(tools), 'dispatch_operations': info['dispatch_operations'],
                      'checks': checks, 'live': live_result}, ensure_ascii=False, indent=2))


if __name__ == '__main__':
    main()
