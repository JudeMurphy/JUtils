//! Case names and argv are shared by the runner and README tables.
pub type Cases = &'static [(&'static str, &'static [&'static str])];
pub const COMMANDS: Cases = &[
    ("grep", &["grep", "-aF", "needle", "code"]),
    ("cut", &["cut", "-d", ":", "-f", "2", "code"]),
    ("head", &["head", "-n", "100", "code"]),
    ("tail", &["tail", "-n", "100", "code"]),
    ("cat", &["cat", "code"]),
    ("sed", &["sed", "-n", "30,100p", "code"]),
    ("ls", &["ls", "-1", "tree"]),
    (
        "find",
        &["find", "tree", "-maxdepth", "1", "-type", "f", "-print"],
    ),
    ("wc", &["wc", "-l", "lines"]),
    ("sort", &["sort", "code"]),
    ("uniq", &["uniq", "code"]),
    ("tr", &["tr", ":", ","]),
    ("awk", &["awk", "{print $1}", "code"]),
];

pub const TRAVERSAL: Cases = &[
    ("pwd", &["pwd", "-P"]),
    ("realpath", &["realpath", "code.link"]),
    ("readlink", &["readlink", "code.link"]),
    ("stat", &["stat", "-f", "%z", "code"]),
    ("dirname", &["dirname", "tree/file123.rs"]),
    ("basename", &["basename", "-s", ".rs", "tree/file123.rs"]),
    ("ls-all", &["ls", "-a", "tree"]),
    ("nl", &["nl", "-ba", "code"]),
    ("rg", &["batch", "rg", "-nF", "needle", "logs"]),
    (
        "find-small",
        &["find", "tree", "-type", "f", "-name", "*.rs"],
    ),
    (
        "find-source",
        &["find", "project", "-name", "*.rs", "-type", "f"],
    ),
    (
        "find-manifest",
        &["find", "project", "-type", "f", "-name", "Cargo.toml"],
    ),
    (
        "cat-window",
        &[
            "pipe",
            "cat",
            "-n",
            "logs",
            "::",
            "sed",
            "-n",
            "1900000,1900020p",
        ],
    ),
    (
        "nl-window",
        &[
            "pipe",
            "nl",
            "-ba",
            "logs",
            "::",
            "sed",
            "-n",
            "1900000,1900020p",
        ],
    ),
];

pub const READS: Cases = &[
    ("status", &["status", "--porcelain"]),
    ("diff", &["diff", "--", "code"]),
    ("log", &["log", "-1", "--format=%s"]),
    ("show", &["show", "HEAD:code"]),
    ("grep", &["grep", "-F", "needle", "--", "code"]),
    ("cat-file", &["cat-file", "-p", "HEAD:code"]),
    ("root", &["-C", "tree", "rev-parse", "--show-toplevel"]),
    ("tracked", &["-C", "tree", "ls-files"]),
    ("tree", &["--no-pager", "ls-tree", "--name-only", "HEAD"]),
    ("blame", &["blame", "-L", "1,20", "HEAD", "--", "code"]),
];

pub const COUNTERS: Cases = &[
    ("awk-code", &["awk", "END {print NR}", "code"]),
    ("sed-code", &["sed", "-n", "$=", "code"]),
    ("grep-code", &["grep", "-c", "^", "code"]),
    ("awk-lines", &["awk", "END {print NR}", "lines"]),
    ("sed-lines", &["sed", "-n", "$=", "lines"]),
    ("grep-lines", &["grep", "-c", "^", "lines"]),
    ("fold-code", &["grep", "-i", "NeEDLe", "code"]),
    ("fold-large", &["grep", "-ic", "NeEDLe", "large"]),
    ("awk-logs", &["awk", "END {print NR}", "logs"]),
    ("sed-logs", &["sed", "-n", "$=", "logs"]),
    ("grep-logs", &["grep", "-Fc", "needle", "logs"]),
    ("blank-lines", &["grep", "-c", "^$", "lines"]),
    ("sed-dense-log", &["sed", "-n", "$=", "dense-log"]),
];

pub const LENGTHS: Cases = &[
    (
        "awk-long",
        &["awk", "length($0)>120 {print NR}", "diagnostics"],
    ),
    (
        "awk-long-count",
        &["awk", "length>120 {n++} END {print n+0}", "diagnostics"],
    ),
    (
        "awk-max",
        &[
            "awk",
            "{if(length>max)max=length} END {print max+0}",
            "diagnostics",
        ],
    ),
    (
        "awk-bytes",
        &["awk", "{n+=length($0)} END {print n+0}", "diagnostics"],
    ),
    (
        "awk-bytes-code",
        &["awk", "{n+=length($0)} END {print n+0}", "code"],
    ),
    (
        "awk-bytes-large",
        &["awk", "{n+=length($0)} END {print n+0}", "large"],
    ),
    (
        "awk-bytes-logs",
        &["awk", "{n+=length($0)} END {print n+0}", "logs"],
    ),
];

pub const LOOKUPS: Cases = &[
    ("awk-key", &["awk", r#"$1 == "needle" {print $2}"#, "logs"]),
    (
        "awk-key-count",
        &["awk", r#"$1 == "needle" {n++} END {print n+0}"#, "large"],
    ),
    ("awk-locations", &["awk", "/needle/ {print NR}", "large"]),
    ("sed-locations", &["sed", "-n", "/^needle/=", "large"]),
    ("grep-locations", &["grep", "-n", "needle", "logs"]),
    ("grep-whole", &["grep", "-Fxc", "src/module_7.rs", "paths"]),
    ("ls-wide", &["ls", "-1A", "wide"]),
    (
        "find-wide",
        &["find", "wide", "-maxdepth", "1", "-type", "f", "-print"],
    ),
];

pub const EXCERPTS: Cases = &[
    ("awk-window", &["awk", "NR>=1900000 && NR<=1900020", "logs"]),
    ("awk-row", &["awk", "NR==30000 {print $2}", "code"]),
    ("awk-fields", &["awk", "{n+=NF} END {print n+0}", "large"]),
    ("awk-final", &["awk", "END {print $0}", "large"]),
    ("sed-final", &["sed", "-n", "$p", "lines"]),
    ("sed-filter", &["sed", "-n", "/^needle/p", "large"]),
    ("grep-prefix", &["grep", "-c", "^needle", "logs"]),
];

pub const SELECTORS: Cases = &[
    ("awk-filter", &["awk", "/needle/", "logs"]),
    ("awk-project", &["awk", "/needle/ {print $2}", "logs"]),
    (
        "awk-count",
        &["awk", "/needle/ {n++} END {print n+0}", "logs"],
    ),
    ("awk-unique", &["awk", "!seen[$0]++", "paths"]),
    ("sort-paths", &["sort", "-u", "paths"]),
    ("sort-cycling", &["sort", "-u", "cycling"]),
    ("awk-cycling", &["awk", "!seen[$0]++", "cycling"]),
    ("sort-shuffled", &["sort", "-u", "shuffled"]),
    ("awk-shuffled", &["awk", "!seen[$0]++", "shuffled"]),
    ("cat-numbered", &["cat", "-n", "large"]),
    ("nl-numbered", &["nl", "-ba", "large"]),
    ("uniq-paths", &["uniq", "-c", "paths"]),
];

pub const EXTRA: Cases = &[
    ("grep-count", &["grep", "-Fc", "needle", "large"]),
    ("cut-attached", &["cut", "-d:", "-f2", "code"]),
    ("head-deep", &["head", "-n", "450000", "large"]),
    ("tail-deep", &["tail", "-n", "450000", "large"]),
    ("cat-number", &["cat", "-n", "code"]),
    ("sed-deep", &["sed", "-n", "450000,450001p", "large"]),
    ("ls-all", &["ls", "-1A", "wide"]),
    (
        "find-default",
        &["find", "wide", "-maxdepth", "1", "-type", "f"],
    ),
    ("wc-words", &["wc", "-w", "code"]),
    ("wc-default", &["wc", "code"]),
    ("sort-large", &["sort", "large"]),
    ("uniq-large", &["uniq", "large"]),
    ("tr-upper", &["tr", "a-z", "A-Z"]),
    ("awk-large", &["awk", "{print $1}", "large"]),
    ("head-dense", &["head", "-n", "9000000", "lines"]),
    ("tail-dense", &["tail", "-n", "9000000", "lines"]),
    ("sed-dense", &["sed", "-n", "9000000,9000100p", "lines"]),
];

pub const RECORDS: Cases = &[
    ("substitute", &["sed", "s/needle/ready/g", "code"]),
    ("column", &["awk", "-F:", "{print $2}", "code"]),
    ("unique", &["sort", "-u", "code"]),
];

pub const SLICES: Cases = &[
    ("invert", &["grep", "-v", "needle", "code"]),
    ("invert-count", &["grep", "-vc", "needle", "code"]),
    ("invert-number", &["grep", "-vn", "needle", "code"]),
    ("byte-range", &["cut", "-b", "8-19", "code"]),
    ("char-suffix", &["cut", "-c", "8-", "code"]),
    ("field", &["cut", "-d:", "-f2", "code"]),
    ("byte-head", &["head", "-c", "4096", "code"]),
    ("byte-tail", &["tail", "-c", "4096", "code"]),
    ("one-line", &["sed", "-n", "16000p", "code"]),
    ("field-awk", &["awk", "-F:", "{print $2}", "code"]),
    ("field-big", &["cut", "-d:", "-f2", "large"]),
    ("field-awk-big", &["awk", "-F:", "{print $2}", "large"]),
];

pub const FILTERS: Cases = &[
    ("grep-number", &["grep", "-Fn", "needle", "code"]),
    ("grep-path", &["grep", "-Fn", "src/module_7.rs", "paths"]),
    ("fold", &["grep", "-i", "NeEDLe", "code"]),
    ("fold-count", &["grep", "-ic", "NeEDLe", "code"]),
    ("fold-number", &["grep", "-in", "NeEDLe", "code"]),
    ("number-all", &["grep", "-n", "module", "code"]),
    ("number-cat", &["cat", "-n", "code"]),
    ("count-uniq", &["uniq", "-c", "code"]),
    ("delete", &["tr", "-d", ":"]),
    ("strip-cr", &["tr", "-d", "\\r"]),
];

pub const SCANS: Cases = &[
    ("plain", &["grep", "needle", "code"]),
    ("number", &["grep", "-n", "needle", "code"]),
    ("count", &["grep", "-c", "needle", "code"]),
    ("fixed-count", &["grep", "-Fc", "needle", "large"]),
    ("fixed-number", &["grep", "-Fn", "needle", "large"]),
    ("stream", &["grep", "-aF", "needle", "large"]),
];

pub const WORDS: Cases = &[
    ("words-code", &["wc", "-w", "code"]),
    ("words-large", &["wc", "-w", "large"]),
    ("words-logs", &["wc", "-w", "logs"]),
    ("counts-code", &["wc", "code"]),
    ("counts-large", &["wc", "large"]),
    ("counts-logs", &["wc", "logs"]),
];

pub const LARGE: Cases = &[
    ("large-grep", &["grep", "-aF", "needle", "large"]),
    ("large-cut", &["cut", "-d", ":", "-f", "2", "large"]),
    ("large-tr", &["tr", ":", ","]),
    ("large-sed", &["sed", "-n", "30,100p", "large"]),
];
