#!/usr/bin/env python3
"""Inventory runtime ZIP's actual packaged notices; this is not a licensing audit."""
import argparse
from email.parser import BytesParser
from email.policy import default
import json
from pathlib import Path, PurePosixPath
import re
import zipfile

NOTICE = re.compile(r"(^|[./_-])(notice|licen[cs]e|copying|copyright)([./_-]|$)", re.I)


def inventory(location):
    with zipfile.ZipFile(location) as z:
        names = set(z.namelist())
        result = []
        for path in sorted(n for n in names if n.startswith("packages/") and n.endswith(".dist-info/METADATA")):
            info = z.getinfo(path)
            if info.file_size > 4 * 1024**2:
                raise ValueError("Wheel metadata exceeds inventory limit.")
            meta = BytesParser(policy=default).parsebytes(z.read(path), headersonly=True)
            folder = PurePosixPath(path).parent.as_posix()
            docs = [x for x in sorted(names) if x.startswith(folder + "/") and ("/licenses/" in x or NOTICE.search(x.split(folder + "/",1)[1]))]
            result.append({
                "package": meta.get("Name"), "version": meta.get("Version"),
                "declaredLicenseExpression": meta.get("License-Expression"),
                "declaredLicenseHeader": (meta.get("License") or "").splitlines()[0][:400] if meta.get("License") else None,
                "licenseClassifiers": [x for x in meta.get_all("Classifier",[]) if x.startswith("License ::")],
                "packagedNoticeFiles": docs,
            })
        other = sorted(x for x in names if not x.endswith("/METADATA") and NOTICE.search(x.split("/")[-1]) and ".dist-info/" not in x)
    return {"distributionAuditComplete": False, "archive": location.name, "packageCount": len(result), "wheels": result, "otherNoticeFiles": other,
            "needsManualReview": sorted(x["package"] for x in result if not x["packagedNoticeFiles"] or not (x["declaredLicenseExpression"] or x["declaredLicenseHeader"] or x["licenseClassifiers"]))}


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("archive", type=Path)
    args=p.parse_args()
    print(json.dumps(inventory(args.archive),indent=2))


if __name__=="__main__":
    main()
