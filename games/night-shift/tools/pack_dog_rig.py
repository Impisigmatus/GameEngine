"""Pack the numbered body and limb renders produced by render_imported_dog.py."""

import argparse
from pathlib import Path

from export_cat_rig import pack_body, pack_imported_limbs


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bake", type=Path)
    args = parser.parse_args()
    pack_body(args.bake, 32 * 5, "dog-rig-body")
    # Deep transparent fur can leave black samples on the cut surfaces.
    pack_imported_limbs(args.bake, "dog-rig-legs.png", discard_black=True)
