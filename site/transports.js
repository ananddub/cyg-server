(() => {
  'use strict';
  const T = {
    webrtc: { via: 'webrtc', lat: '~18 ms', seg: [['IP', 20, 'ip'], ['UDP', 8, 'ip'], ['DTLS+SCTP', 25, 'tr'], ['CYG', 8, 'cyg']], ord: 'Unordered', reach: 'All browsers',
      note: 'Unreliable, unordered DataChannels carry the delta stream. ICE, STUN and TURN get through NAT with no port forwarding.' },
    quic: { via: 'quic', lat: '~22 ms', seg: [['IP', 20, 'ip'], ['UDP', 8, 'ip'], ['QUIC', 12, 'tr'], ['CYG', 8, 'cyg']], ord: 'No HOL blocking', reach: 'Native clients',
      note: 'Independent streams mean a lost packet never stalls the others. Encrypted by default with TLS 1.3.' },
    udp: { via: 'udp', lat: '~12 ms', seg: [['IP', 20, 'ip'], ['UDP', 8, 'ip'], ['CYG', 8, 'cyg']], ord: 'ARQ optional', reach: 'Native clients',
      note: 'Smallest possible framing: the 8-byte CYG header sits directly in the datagram. ARQ for reliable frames, optional ChaCha20-Poly1305.' },
    ws: { via: 'ws', lat: '~38 ms', seg: [['IP', 20, 'ip'], ['TCP', 20, 'ip'], ['WS', 6, 'tr'], ['CYG', 8, 'cyg']], ord: 'Ordered, HOL', reach: 'Everywhere',
      note: 'Rides ordinary HTTP(S) ports, so proxies and strict firewalls let it through. Ordered, so a lost packet delays the rest.' }
  };
  const $ = (id) => document.getElementById(id);
  const chips = $('txChips'); if (!chips) return;
  let cur = 'webrtc';
  function show(k) {
    const d = T[k]; cur = k;
    chips.querySelectorAll('button').forEach((b) => b.setAttribute('aria-selected', String(b.dataset.t === k)));
    $('txUrl').innerHTML = '<span class="f">connect</span>("<span class="s">cyg://host/room</span><span class="q">?via=' + d.via + '</span>")';
    const tot = d.seg.reduce((a, s) => a + s[1], 0);
    $('txTotal').textContent = tot + ' B';
    $('txBytes').innerHTML = d.seg.map((s) => '<span class="k-' + s[2] + '" style="flex:' + s[1] + ' 1 0">' + s[0] + ' ' + s[1] + '</span>').join('');
    $('kLat').textContent = d.lat; $('kOvh').textContent = tot + ' bytes'; $('kOrd').textContent = d.ord; $('kReach').textContent = d.reach;
    $('txNote').textContent = d.note;
  }
  chips.addEventListener('click', (e) => { const b = e.target.closest('button[data-t]'); if (b) show(b.dataset.t); });
  chips.addEventListener('keydown', (e) => {
    const ks = Object.keys(T), i = ks.indexOf(cur);
    const n = e.key === 'ArrowDown' || e.key === 'ArrowRight' ? 1 : e.key === 'ArrowUp' || e.key === 'ArrowLeft' ? -1 : 0;
    if (!n) return; e.preventDefault();
    const k = ks[(i + n + ks.length) % ks.length]; show(k); chips.querySelector('[data-t="' + k + '"]').focus();
  });
  $('txCopy').addEventListener('click', () => {
    const t = 'connect("cyg://host/room?via=' + T[cur].via + '")', b = $('txCopy');
    try { navigator.clipboard.writeText(t); } catch (_) {}
    b.textContent = 'Copied'; b.classList.add('done');
    setTimeout(() => { b.textContent = 'Copy'; b.classList.remove('done'); }, 1400);
  });
  show('webrtc');
})();
