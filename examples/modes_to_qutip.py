#!/usr/bin/env python3
"""Load a LabSetup `modes.json` export into QuTiP.

Usage:
    python examples/modes_to_qutip.py modes.json
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import numpy as np
import qutip as qt


def load_modes(path: Path) -> tuple[dict, qt.Qobj | None]:
    data = json.loads(path.read_text(encoding="utf-8"))
    if data.get("format") != "labsetup-modes":
        raise ValueError(f"Expected format 'labsetup-modes', got {data.get('format')!r}")

    unitary_data = data.get("unitary")
    if unitary_data is None:
        return data, None

    matrix = np.asarray(unitary_data["real"], dtype=float) + 1j * np.asarray(
        unitary_data["imag"], dtype=float
    )
    return data, qt.Qobj(matrix)


def main() -> int:
    path = Path(sys.argv[1]) if len(sys.argv) > 1 else Path("modes.json")
    data, u_op = load_modes(path)

    print(f"Title:    {data.get('title', '')}")
    print(f"Paths:    {len(data['paths'])} ({len(data['modes'])} H/V modes)")
    print(f"Elements: {[e['name'] + ' (' + e['kind'] + ')' for e in data['elements']]}")
    print(f"Inputs:   {data['inputs']}")
    print(f"Outputs:  {data['outputs']}")

    if u_op is None:
        print(f"Lossy / non-unitary: {data.get('lossless_note')}")
        return 0

    n_out, n_in = u_op.shape
    print(f"Transfer matrix U shape: {n_out} x {n_in} (square={n_out == n_in})")
    isometry_err = np.max(np.abs((u_op.dag() * u_op - qt.qeye(n_in)).full()))
    print(f"Max |U†U - I| = {isometry_err:.2e}")

    # Propagate a single photon in the first input mode across the single-photon subspace.
    psi_in = qt.basis(n_in, 0)
    psi_out = u_op * psi_in
    probs = np.abs(psi_out.full().ravel()) ** 2
    for mode_id, prob in zip(data["outputs"], probs):
        if prob > 1e-6:
            print(f"  P({mode_id} | {data['inputs'][0]}) = {prob:.4f}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
