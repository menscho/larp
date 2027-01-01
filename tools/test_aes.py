"""AES-GCM interoperability with Python cryptography using throwaway keys."""
from pathlib import Path
import os
import sys
import subprocess as sp
import tempfile
from cryptography.hazmat.primitives.ciphers.aead import AESGCM

ROOT = Path(__file__).resolve().parents[1]
PROGRAM = b"""
(buf key u8 32)(assert (== (read key) 32))
(buf aad u8 7)(assert (== (read aad) 7))
(buf msg u8 4096)(buf packet u8 4124)
(buf operation u8 1) (assert (== (read operation) 1))
(if (== (get operation 0) 0)
  (do
    (let n (read msg))
    (aes_seal key (slice msg 0 n) aad (slice packet 0 (+ n 28)))
    (write packet (+ n 28)))
  (do
    (let n (read packet))
    (assert (>= n 28))
    (map x msg 255)
    (let valid (aes_open key (slice packet 0 n) aad (slice msg 0 (- n 28))))
    (print valid)
    (write msg (- n 28))))
(wipe key)(wipe msg)
"""


def check(exe):
    for n in (0, 1, 15, 16, 17, 1000, 4000):
        key = AESGCM.generate_key(bit_length=256)
        aes = AESGCM(key)
        msg, aad = os.urandom(n), os.urandom(7)
        packet = sp.check_output([exe], input=key+aad+b"\0"+msg, timeout=10)
        assert len(packet) == n + 28
        assert aes.decrypt(packet[:12],packet[12:],aad) == msg
        nonce = os.urandom(12)
        other = nonce + aes.encrypt(nonce,msg,aad)
        result = sp.check_output([exe], input=key+aad+b"\1"+other, timeout=10)
        assert result == b"true\n" + msg
        different = bytes([aad[0] ^ 1]) + aad[1:]
        for header, body in [(different, other), (aad, other[:-1]+bytes([other[-1]^1]))]:
            out = sp.check_output([exe],input=key+header+b"\1"+body,timeout=10)
            assert out == b"false\n" + bytes(n)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=ROOT/"target") as work:
        exe = Path(work) / "interop.exe"
        fast = "--fast" in sys.argv
        for mode in (["fast"] if fast else ["size","speed"]):
            sp.check_output([ROOT/"larp.exe","build","-","--fresh","--backend" if fast else "--opt",mode,"-o",exe],input=PROGRAM)
            check(exe)
            print(f"{mode} passed for 7 lengths, both directions, invalid tags and mismatched associated data")
