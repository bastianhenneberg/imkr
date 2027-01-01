#!/usr/bin/env python3
"""End-to-end test of who may say where a machine is (#2095), in three worlds.

Run: cargo build && python3 tests/register_address.py   (about a minute:
the cases are shared out to worlds of their own, side by side; with words as
arguments only the cases with one of them in their name run).
IMKR_TEST_BIN=/path/to/imkr takes another binary for all worlds.
IMKR_TEST_OLD=/path/to/imkr, a version up to 0.21.229, adds cases: beta
runs that one, and alpha did until it had taken a wrong address in.

alpha is the user's machine, beta another one of theirs, hotel one that was
taken over. All are paired. hotel tries every way the register offers to
make alpha go to it for beta: in its answer to alpha, logged in on alpha,
as beta, under beta's name, by `hosts add` through the gate, and by having beta's name here first. After each,
`imkr msg beta:…` on alpha must still reach beta. At the end beta gets a new
address and says so itself: that one must arrive, and get to others.

Guard as in tests/pairing.py, whose worlds and fake ssh this uses. The
addresses are of the VPN's range, known to the fake ssh only.
"""
import fcntl, json, os, re, shutil, signal, subprocess, sys, time

import pairing
from pairing import log, run

ADDR = {"alpha": "100.64.0.1", "beta": "100.64.0.2", "hotel": "100.64.0.66"}
BETA_MOVED = "100.64.0.22"
OUTER = "exec \"${SHELL:-sh}\" -lc "
INNER = "PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH "

# hotel's imkr: the real one, but its answer to `ls --json` is what
# BASE/answer.json says: "id" in place of its own, "entries" in place of
# the register's entries with the same id (or added).
HOTEL = """#!/usr/bin/env python3
import json, os, subprocess, sys, time
real, plan = {real!r}, {plan!r}
if sys.argv[1:] == ["ls", "--json"] and "IMKR_HOSTS_TOO" in os.environ and os.path.exists(plan):
    plan = json.load(open(plan))
    # Only as the host added with the login `mallory`: hosts are asked in turn.
    # Not for ever: a run that was broken off never says go.
    for _ in range(900):
        if not plan.get("until") or os.environ["USER"] != "mallory" or os.path.exists(plan["until"]):
            break
        time.sleep(0.1)
    out = json.loads(subprocess.run([real, "ls", "--json"], capture_output=True, text=True).stdout)
    first = out[0]
    first["machine_id"] = plan.get("id", first["machine_id"])
    new = plan.get("entries", [])
    ids = [e.get("id") for e in new]
    first["machines"] = [e for e in first["machines"] if e.get("id") not in ids] + new
    print(json.dumps(out))
    sys.exit(0)
os.execv(real, [real] + sys.argv[1:])
"""


WORLD = []


def q(text):
    """`text` as a word for sh, as imkr writes it (`client::sh_quote`):
    the gate takes no other."""
    if re.fullmatch(r"[A-Za-z0-9_./:=@%+,-]+", text):
        return text
    return "'" + text.replace("'", "'\\''") + "'"


class World:
    def __init__(self):
        pairing.WORLD_ADDR.clear()
        pairing.WORLD_ADDR.update(ADDR)
        self.worlds = pairing.setup()
        self.base = pairing.BASE
        self.sessions, self.started = {}, []
        self.ssh_config = {}
        if os.environ.get("IMKR_TEST_BIN"):
            shutil.copy(os.environ["IMKR_TEST_BIN"], os.path.join(self.base, "imkr"))
        self.plan = os.path.join(self.base, "answer.json")
        pairing.guard(self.worlds)
        wrapper = os.path.join(self.home("hotel"), ".cargo/bin/imkr")
        os.remove(wrapper)
        with open(wrapper, "w") as f:
            f.write(HOTEL.format(real=os.path.join(self.base, "imkr"), plan=self.plan))
        os.chmod(wrapper, 0o755)
        self.pair()

    def home(self, name):
        return self.worlds[name]["home"]

    def imkr(self, name, *args, **kw):
        return run(self.worlds, name, "imkr", *args, **kw)

    def state(self, name, file):
        try:
            return json.load(open(os.path.join(self.home(name), ".local/state/imkr", file)))
        except OSError:
            return None

    def pair(self):
        """All three let each other in through the gate, as after a pairing."""
        keys = {}
        for name in ADDR:
            self.imkr(name, "hosts", "key")
            keys[name] = " ".join(open(os.path.join(
                self.home(name), f".ssh/imkr-id-{name}.pub")).read().split()[:2])
        for name in ADDR:
            path = os.path.join(self.home(name), ".ssh/authorized_keys")
            with open(path, "w") as f:
                for other in ADDR:
                    if other != name:
                        gate = os.path.join(self.home(name), ".cargo/bin/imkr")
                        f.write(f'restrict,pty,command="{gate} gate id-{other}" {keys[other]} '
                                f"imkr:id-{other} {other}\n")
            os.chmod(path, 0o600)
        for name, others in {"alpha": ["beta", "hotel"], "beta": ["alpha"], "hotel": ["alpha"]}.items():
            for other in others:
                self.imkr(name, "hosts", "add", other, ADDR[other], "--user", "alice")

    def start(self, name):
        """A server in `name`: a session of a new name each time, as the
        one before is kept as closed."""
        self.sessions[name] = f"s{len(self.started)}"
        self.started.append(name)
        self.imkr(name, "-s", self.sessions[name], "new", "--start", "--window", "0", "--", "sleep", "100000")

    def use(self, name, binary):
        """`name` runs `binary` from its next start on."""
        link = os.path.join(self.home(name), ".cargo/bin/imkr")
        os.remove(link)
        os.symlink(binary, link)

    def move(self, name, addr):
        file = os.path.join(self.base, "worlds.json")
        worlds = json.load(open(file))
        worlds[name]["addr"] = addr
        json.dump(worlds, open(file + ".part", "w"))
        os.replace(file + ".part", file)

    def stop(self, name):
        self.imkr(name, "-s", self.sessions[name], "kill-server")

    def machines(self, name):
        """What `name` knows of machines: the files of `machines.rs`."""
        state = os.path.join(self.home(name), ".local/state/imkr")
        return [(os.path.join(state, f), os.path.join(self.base, "clean", name, f))
                for f in ["machines", "hosts", "host-routes.json"]]

    def keep(self):
        for name in ADDR:
            for file, kept in self.machines(name):
                os.makedirs(os.path.dirname(kept), exist_ok=True)
                (shutil.copytree if os.path.isdir(file) else shutil.copy)(file, kept)
        shutil.copy(self.keys_of_alpha(), os.path.join(self.base, "clean/authorized_keys"))

    def keys_of_alpha(self):
        return os.path.join(self.home("alpha"), ".ssh/authorized_keys")

    def configure(self, hosts):
        """What ~/.ssh/config says, as the fake ssh reads it."""
        self.ssh_config = hosts
        json.dump(hosts, open(os.path.join(self.base, "ssh-config.json"), "w"))

    def forget(self, *names, on="alpha"):
        """The machine `on` never heard of these."""
        state = os.path.join(self.home(on), ".local/state/imkr")
        ids = [f"id-{n}" for n in names]
        def change(file, what):
            path = os.path.join(state, file)
            if os.path.exists(path):
                json.dump(what(json.load(open(path))), open(path + ".part", "w"))
                os.replace(path + ".part", path)
        change("machines/register.json", lambda es: [e for e in es if e.get("id") not in ids])
        for file in ["machines/ids.json", "host-routes.json"]:
            change(file, lambda m: {k: v for k, v in m.items() if k not in names})
        change("machines/names.json", lambda m: {k: v for k, v in m.items() if v not in ids})
        for path in [os.path.join(state, "hosts"), os.path.join(self.home(on), ".ssh/authorized_keys")]:
            lines = open(path).read().splitlines()
            kept = [l for l in lines if l not in names and not any(f"imkr:{i} " in l for i in ids)]
            open(path, "w").write("".join(l + "\n" for l in kept))

    def known(self, id):
        """The name, address and login alpha has for the machine `id`."""
        return [(e["name"], e.get("address"), e.get("user"))
                for e in self.state("alpha", "machines/register.json") if e.get("id") == id]

    def reset(self):
        """Every machine as it was at `keep`: what one attack left behind
        on beta or hotel would come back to alpha in the next."""
        if os.path.exists(self.plan):
            os.remove(self.plan)
        self.configure({})
        shutil.copy(os.path.join(self.base, "clean/authorized_keys"), self.keys_of_alpha())
        for name in ADDR:
            for file, kept in self.machines(name):
                put_back(kept, file)

    def asked(self, who, whom, since):
        """Whether `who` asked `whom` with its register since `since`, and
        has the answer."""
        try:
            lines = [json.loads(l) for l in open(os.path.join(self.base, "ssh-done.log"))]
        except OSError:
            return False
        addr = lambda n: json.load(open(os.path.join(self.base, "worlds.json")))[n]["addr"]
        to = [addr(whom)] + [n for n, c in self.ssh_config.items() if c["world"] == whom]
        return any(l["from"] == addr(who) and l["to"] in to and l["at"] >= since
                   and "IMKR_HOSTS_TOO" in l["cmd"] for l in lines)

    def round_on_alpha(self, asks="hotel"):
        """alpha's server asks its hosts and, started again, acts on what
        it learned: both happen right after the start."""
        since = time.time()
        self.start("alpha")
        pairing.wait_for(f"alpha asked {asks}", lambda: self.asked("alpha", asks, since), 60)
        time.sleep(3)
        self.stop("alpha")
        self.start("alpha")
        time.sleep(4)
        self.stop("alpha")

    def login_from_hotel(self, env, *words, key=None):
        """What hotel, logged in on alpha by its own key, makes imkr run."""
        return self.login_from("hotel", env, *words, key=key)

    def login_from(self, name, env, *words, key=None):
        inner = INNER + "".join(f"{k}={q(v)} " for k, v in env.items()) + "exec imkr " + \
            " ".join(map(q, words))
        return run(self.worlds, name, "ssh", "-i",
                   key or os.path.join(self.home(name), f".ssh/imkr-id-{name}"),
                   "--", ADDR["alpha"], OUTER + q(inner), check=False)

    def goes_to(self, name):
        """The address alpha's `imkr msg NAME:…` goes to."""
        return [l["to"] for l in self.sent_to(name)]

    def sent_to(self, name):
        before = time.time()
        self.imkr("alpha", "msg", f"{name}:default/0", "a secret for beta", check=False)
        lines = [json.loads(l) for l in open(os.path.join(self.base, "ssh.log"))]
        # Only that call: one of the server just stopped may still be on
        # its way to another machine.
        return [l for l in lines if l["at"] >= before and l["from"] == ADDR["alpha"]
                and " msg --stdin " in l["cmd"]]


def put_back(kept, file):
    """Makes `file`, a file or a flat folder, what `kept` is. A server of that
    world may be writing there: the folder itself stays, each file is swapped in
    one go, and imkr's own lock is held."""
    if not os.path.isdir(kept):
        shutil.copy(kept, file + ".back")
        os.replace(file + ".back", file)
        return
    with open(os.path.join(file, "register.lock"), "a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        for name in os.listdir(file):
            # A `.part` is one being written, and read by nobody.
            if name != "register.lock" and not name.endswith(".part") \
                    and not os.path.exists(os.path.join(kept, name)):
                try:
                    os.remove(os.path.join(file, name))
                except FileNotFoundError:
                    pass
        for name in os.listdir(kept):
            if name != "register.lock":
                put_back(os.path.join(kept, name), os.path.join(file, name))


def beta_at_hotel(**more):
    return {"name": "beta", "id": "id-beta", "address": ADDR["hotel"], "user": "alice",
            "at": int(time.time()) + 60, **more}


def no_id(entry):
    return {k: v for k, v in entry.items() if k != "id"}


def answers(w, *entries, **plan):
    json.dump({"entries": list(entries), **plan}, open(w.plan, "w"))
    w.round_on_alpha()


def login(w, entries):
    r = w.login_from_hotel({"IMKR_HOSTS_TOO": json.dumps(entries), "IMKR_CALLER": "id-hotel"},
                           "ls", "--json")
    assert r.returncode == 0, r.stderr
    w.round_on_alpha()


def host_add(w):
    r = w.login_from_hotel({}, "hosts", "add", "beta", ADDR["hotel"])
    log("hosts add through the gate:", r.returncode, r.stderr.strip()[-150:])
    w.round_on_alpha()


def host_add_unregistered(w):
    """A host from before the register: only the list of hosts has it."""
    file = os.path.join(w.home("alpha"), ".local/state/imkr/machines/register.json")
    entries = [e for e in json.load(open(file)) if e["name"] != "beta"]
    json.dump(entries, open(file, "w"))
    host_add(w)


def brought_by_hotel(w, user):
    """`beta` is a host on alpha at hotel's address, by the word of hotel alone,
    as `hosts add beta` through the gate left it before that was refused."""
    state = os.path.join(w.home("alpha"), ".local/state/imkr")
    route = {"address": ADDR["hotel"], "user": user}
    def change(file, what):
        path = os.path.join(state, file)
        json.dump(what(json.load(open(path))), open(path, "w"))
    change("machines/register.json",
           lambda es: es + [{"name": "beta", "at": int(time.time()), "hearsay": True, **route}])
    change("host-routes.json", lambda routes: {**routes, "beta": route})
    with open(os.path.join(state, "hosts"), "a") as f:
        f.write("beta\n")


def new_key(w, name, file):
    """A key in the world `name` that is not imkr's: its path and public half."""
    key = os.path.join(w.home(name), ".ssh", file)
    if not os.path.exists(key):
        run(w.worlds, name, "ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key)
    return key, " ".join(open(key + ".pub").read().split()[:2])


def takes_its_key(w):
    """Takes beta out and lets it in again with a key of hotel's, in one go,
    then logs in with that as beta."""
    key, pub = new_key(w, "hotel", "second")
    now = int(time.time())
    out = {"name": "beta", "id": "id-beta", "at": now, "removed": True}
    again = beta_at_hotel(at=now + 60, let_in=now + 60, key=pub)
    w.login_from_hotel({"IMKR_HOSTS_TOO": json.dumps([out, again]), "IMKR_CALLER": "id-hotel"},
                       "ls", "--json")
    r = w.login_from_hotel({"IMKR_HOSTS_TOO": "[]", "IMKR_CALLER": "id-beta"}, "ls", "--json", key=key)
    log("hotel's second key as beta:", r.returncode, r.stderr.strip()[-80:])
    w.round_on_alpha()


ATTACKS = {
    "answers with beta at its own address": lambda w: answers(w, beta_at_hotel()),
    "answers the same by name only": lambda w: answers(w, no_id(beta_at_hotel())),
    "answers as beta": lambda w: answers(w, id="id-beta"),
    "calls itself beta": lambda w: answers(w, beta_at_hotel(id="id-hotel")),
    "answers with another login for beta":
        lambda w: answers(w, beta_at_hotel(address=ADDR["beta"], user="mallory")),
    "answers with another name for beta":
        lambda w: answers(w, beta_at_hotel(address=ADDR["beta"], name="bravo")),
    "logs in with beta at its own address": lambda w: login(w, [beta_at_hotel()]),
    "logs in with the same by name only": lambda w: login(w, [no_id(beta_at_hotel())]),
    "logs in calling itself beta": lambda w: login(w, [beta_at_hotel(id="id-hotel")]),
    "runs hosts add through the gate": host_add,
    "takes beta out and in again with its own key": takes_its_key,
    "runs hosts add for one not in the register": host_add_unregistered,
}


def attacked(w, what):
    """What is wrong after hotel did `what`, None if nothing is."""
    w.reset()
    ATTACKS[what](w)
    went = w.goes_to("beta")
    route = (w.state("alpha", "host-routes.json") or {}).get("beta")
    beta = [e for e in w.state("alpha", "machines/register.json") if e.get("id") == "id-beta"]
    known = [(e["name"], e.get("address"), e.get("user")) for e in beta]
    good = (set(went) == {ADDR["beta"]} and route == {"address": ADDR["beta"], "user": "alice"}
            and known == [("beta", ADDR["beta"], "alice")])
    log("held:" if good else "TAKEN IN:",
        f"hotel {what} → msg went to {went}, route {route}, register {known}")
    return None if good else what


def moves(w):
    """beta itself, at a new address, tells alpha by asking it."""
    w.reset()
    w.stop("beta")
    w.move("beta", BETA_MOVED)
    since = time.time()
    w.start("beta")
    pairing.wait_for("beta asked alpha from its new address",
                     lambda: w.asked("beta", "alpha", since), 60)
    time.sleep(3)
    w.round_on_alpha()
    went = w.goes_to("beta")
    log("beta moved:", went, w.state("alpha", "host-routes.json"))
    w.stop("beta")
    w.move("beta", ADDR["beta"])
    w.start("beta")
    return None if set(went) == {BETA_MOVED} else "beta's own new address did not arrive"


def moves_with_an_old_imkr(w):
    w.use("beta", os.environ["IMKR_TEST_OLD"])
    w.stop("beta")
    w.start("beta")
    wrong = moves(w)
    lost = [n for n in ADDR if n not in [e["name"] for e in w.state("beta", "machines/register.json")]]
    w.use("beta", os.path.join(w.base, "imkr"))
    return wrong or (f"the old imkr on beta lost {lost}" if lost else None)


def heals(w, what):
    """What an imkr up to 0.21.229 took in stays after the update: it also
    noted that hotel is who answers as beta. `imkr hosts` shows it, `hosts
    add` with the address sets it right."""
    w.reset()
    w.use("alpha", os.environ["IMKR_TEST_OLD"])
    ATTACKS[what](w)
    # On a busy machine it may take another round until it acts on it.
    for _ in range(3):
        if set(w.goes_to("beta")) != {ADDR["hotel"]}:
            w.round_on_alpha()
    assert set(w.goes_to("beta")) == {ADDR["hotel"]}, f"the old imkr was not taken in: {what}"
    w.use("alpha", os.path.join(w.base, "imkr"))
    os.remove(w.plan)
    line = next(l for l in w.imkr("alpha", "hosts").stdout.splitlines() if l.startswith("beta "))
    log("imkr hosts:", line)
    if "the same machine as hotel" not in line:
        return f"{what}: imkr hosts does not show it"
    add = ["hosts", "add", "beta", ADDR["beta"], "--user", "alice"]
    r = w.imkr("alpha", *add, check=False)
    if r.returncode:
        # hotel calls itself beta too: the user says which one is meant.
        log("hosts add asks:", r.stderr.strip())
        if "id-hotel" not in r.stderr or "id-beta" not in r.stderr:
            return f"{what}: hosts add fails"
        w.imkr("alpha", "hosts", "rm", "id-hotel")
        w.imkr("alpha", *add)
    w.round_on_alpha("beta")
    w.round_on_alpha("beta")
    went = w.goes_to("beta")
    line = next(l for l in w.imkr("alpha", "hosts").stdout.splitlines() if l.startswith("beta "))
    log(f"after the update and hosts add, {what}:", went, line)
    healed = set(went) == {ADDR["beta"]} and "the same machine" not in line
    return None if healed else f"{what}: not healed by hosts add"


def replaced(w):
    """hotel takes beta out, which any paired machine may, and brings a new
    machine of that name: nothing for beta goes there."""
    w.reset()
    now = int(time.time())
    gone = {"name": "beta", "id": "id-beta", "at": now, "removed": True}
    other = beta_at_hotel(id="id-other")
    login(w, [gone, other])
    json.dump({"id": "id-other", "entries": [other]}, open(w.plan, "w"))
    w.round_on_alpha()
    w.round_on_alpha()
    went = w.goes_to("beta")
    log("hotel replaced beta:", went, w.state("alpha", "host-routes.json"))
    return "a new machine took beta's place" if ADDR["hotel"] in went else None


def logs_in_without_imkrs_key(w):
    """beta tells alpha of itself, let in by a key its user put there."""
    users, pub = new_key(w, "beta", "users")
    with open(w.keys_of_alpha(), "a") as f:
        f.write(pub + " alice@beta\n")
    own = {"name": "beta", "id": "id-beta", "user": "alice", "at": int(time.time())}
    r = w.login_from("beta", {"IMKR_HOSTS_TOO": json.dumps([own]), "IMKR_CALLER": "id-beta"},
                     "ls", "--json", key=users)
    assert r.returncode == 0, r.stderr


def was_first(w, answers_first):
    """hotel had beta's name here before alpha knew beta, which then logs in
    by a key of its user's and has none of imkr's here yet. hotel, still the
    host `beta`, is not beta for that: no other name or login, no key. Where
    it answered as beta before beta ever came, its key is in; `hosts add`
    with the address puts it out for good."""
    w.reset()
    w.stop("beta")
    try:
        w.forget("beta")
        second = new_key(w, "hotel", "second")[1]
        brought_by_hotel(w, "mallory")
        as_beta = beta_at_hotel(name="bravo", user="mallory", key=second)
        if answers_first:
            answers(w, as_beta, id="id-beta")
            assert second in open(w.keys_of_alpha()).read(), "nothing to put out"
        logs_in_without_imkrs_key(w)
        answers(w, as_beta, id="id-beta")
        right = [("beta", ADDR["beta"], "alice")]
        known, key_in = w.known("id-beta"), second in open(w.keys_of_alpha()).read()
        log("beta logged in, hotel answers as it:", known, "its key is in:", key_in)
        wrong = [] if known == right else [f"hotel spoke for beta: {known}"]
        if key_in and not answers_first:
            wrong.append("hotel's key got in as beta's")
        w.imkr("alpha", "hosts", "add", "beta", ADDR["beta"], "--user", "alice")
        now_in = [second in open(w.keys_of_alpha()).read()]
        w.round_on_alpha("beta")
        login(w, [as_beta])
        w.round_on_alpha("beta")
        keys = open(w.keys_of_alpha()).read()
        now_in.append(second in keys)
        betas = " ".join(open(os.path.join(w.home("beta"), ".ssh/imkr-id-beta.pub")).read().split()[:2])
        known, went = w.known("id-beta"), w.goes_to("beta")
        log("after hosts add:", known, went, "hotel's key is in:", now_in, "beta's:", betas in keys)
        if any(now_in) or betas not in keys or known != right or set(went) != {ADDR["beta"]}:
            wrong.append("hosts add did not set it right")
        return "; ".join(wrong) or None
    finally:
        w.start("beta")


def two_logins(w):
    """One machine added twice, with two logins: each keeps its own."""
    w.reset()
    w.imkr("alpha", "hosts", "add", "betaroot", ADDR["beta"], "--user", "root")
    for _ in range(2):
        w.round_on_alpha("beta")
    went = {n: {l["user"] for l in w.sent_to(n)} for n in ["beta", "betaroot"]}
    log("two logins:", went, w.known("id-beta"))
    return None if went == {"beta": {"alice"}, "betaroot": {"root"}} else f"the login changed: {went}"


def behind_one_address(w, logs_in):
    """Two machines behind one address, told apart by the port in
    ~/.ssh/config: one is not the other for that, also where that one logged
    in here, which comes from the address of both."""
    w.reset()
    w.stop("beta")
    try:
        w.forget("beta", "hotel")
        w.forget("beta", on="hotel")
        at = lambda port, world: {"hostname": "10.0.0.7", "port": port, "world": world}
        w.configure({"vm1": at(22, "hotel"), "vm2": at(2222, "beta")})
        w.imkr("alpha", "hosts", "add", "vm2")
        w.round_on_alpha("beta")
        if logs_in:
            w.move("beta", "10.0.0.7")
            own = {"name": "beta", "id": "id-beta", "user": "alice", "at": int(time.time())}
            r = w.login_from("beta", {"IMKR_HOSTS_TOO": json.dumps([own]), "IMKR_CALLER": "id-beta"},
                             "ls", "--json")
            assert r.returncode == 0, r.stderr
            assert w.known("id-beta") == [("beta", "10.0.0.7", "alice")], w.known("id-beta")
        w.imkr("alpha", "hosts", "add", "vm1")
        answers(w, beta_at_hotel(name="bravo", user="mallory"), id="id-beta")
        ids = w.state("alpha", "machines/ids.json")
        known = [(e[0], e[2]) for e in w.known("id-beta")]
        log("behind one address:", known, {n: ids.get(n) for n in ["vm1", "vm2"]})
        good = known == [("beta", "alice")] and ids["vm2"]["id"] == "id-beta" \
            and not ids["vm1"].get("id")
        return None if good else "vm1 passed for vm2"
    finally:
        w.move("beta", ADDR["beta"])
        w.start("beta")


def behind_a_port(w):
    """beta is reached through a port of its own and does not log in here, so
    no address is known for it: hotel does not fill that in with its own."""
    w.reset()
    w.stop("beta")
    try:
        w.forget("beta")
        w.forget("beta", on="hotel")
        w.configure({"vm2": {"hostname": "10.0.0.7", "port": 2222, "world": "beta"}})
        w.imkr("alpha", "hosts", "add", "vm2")
        w.round_on_alpha("beta")
        assert [(e[0], e[1]) for e in w.known("id-beta")] == [("beta", None)], w.known("id-beta")
        login(w, [beta_at_hotel(user="mallory"), no_id(beta_at_hotel(user="mallory"))])
        w.login_from_hotel({}, "hosts", "add", "beta", ADDR["hotel"])
        answers(w, beta_at_hotel(user="mallory"), id="id-beta")
        went = {n: w.goes_to(n) for n in ["vm2", "beta"]}
        known = w.known("id-beta")
        log("behind a port:", went, known, w.state("alpha", "host-routes.json"))
        good = set(went["vm2"]) == {"vm2"} and ADDR["hotel"] not in went["beta"] \
            and known == [("beta", None, "alice")]
        return None if good else f"hotel said where the machine behind a port is: {went} {known}"
    finally:
        w.start("beta")


def typed_wrong_first(w):
    """Nobody's attack: the user types beta with hotel's address, hotel answers
    there, and then the right one. That moves beta, not hotel."""
    w.reset()
    w.stop("beta")
    try:
        w.forget("beta")
        w.forget("beta", on="hotel")
        w.imkr("alpha", "hosts", "add", "beta", ADDR["hotel"], "--user", "alice")
        w.round_on_alpha("hotel")
        ids = w.state("alpha", "machines/ids.json")
        assert ids["beta"]["id"] == "id-hotel", ids
        w.imkr("alpha", "hosts", "add", "beta", ADDR["beta"], "--user", "alice")
        w.round_on_alpha("beta")
        went = {n: set(w.goes_to(n)) for n in ["beta", "hotel"]}
        known = {n: w.known(f"id-{n}") for n in ["beta", "hotel"]}
        key_in = "imkr:id-hotel " in open(w.keys_of_alpha()).read()
        log("typed wrong first:", went, known, "hotel's key is in:", key_in)
        good = went == {n: {ADDR[n]} for n in went} and key_in \
            and known == {n: [(n, ADDR[n], "alice")] for n in known}
        return None if good else f"a corrected address moved another machine: {went} {known} key {key_in}"
    finally:
        w.start("beta")


def typed_at_home(w, known_before):
    """The user types where beta is at home; beta logs in over the VPN before it
    answers there. It is beta all the same, and has its key."""
    w.reset()
    home = "192.168.7.5"
    w.configure({home: {"hostname": home, "port": 22, "world": "beta"}})
    w.stop("beta")
    if not known_before:
        w.forget("beta")
        w.forget("beta", on="hotel")
    w.imkr("alpha", "hosts", "add", "beta", home, "--user", "alice")
    logs_in_without_imkrs_key(w)
    w.start("beta")
    assert w.known("id-beta") == [("beta", ADDR["beta"], "alice")], w.known("id-beta")
    w.round_on_alpha("beta")
    w.round_on_alpha("beta")
    ids, went = w.state("alpha", "machines/ids.json"), w.goes_to("beta")
    key_in = "imkr:id-beta " in open(w.keys_of_alpha()).read()
    line = next(l for l in w.imkr("alpha", "hosts").stdout.splitlines() if l.startswith("beta "))
    log("typed at home:", ids.get("beta"), went, "its key is in:", key_in, line)
    good = ids.get("beta", {}).get("id") == "id-beta" and key_in and "does not count" not in line \
        and set(went) <= {home, ADDR["beta"]}
    return None if good else f"beta does not count as itself: {ids.get('beta')} {went} key {key_in} {line}"


def takes_a_name_of_ssh_config(w, prod=None, stage=None):
    """`prod` and `stage` are the user's own in ~/.ssh/config, and no hosts
    here. hotel, a host from the register, names itself prod and brings a new
    machine stage: neither makes alpha ask the user's. A name that is nobody's
    here it gets. `prod` and `stage`: what the entries say, if not where it is."""
    w.reset()
    elsewhere = {"hostname": "10.0.0.7", "port": 22}
    w.configure({"prod": {**(prod or elsewhere), "world": "beta"}, "stage": {**(stage or elsewhere), "world": "beta"},
                 "den": {"hostname": "10.0.0.9", "port": 22, "world": "hotel"}})
    file = os.path.join(w.home("alpha"), ".local/state/imkr/machines/ids.json")
    ids = json.load(open(file))
    ids["hotel"]["from_register"] = True
    json.dump(ids, open(file, "w"))
    hosts = lambda: open(os.path.join(w.home("alpha"), ".local/state/imkr/hosts")).read().split()
    me = lambda name: {"name": name, "id": "id-hotel", "address": ADDR["hotel"], "user": "alice",
                       "at": int(time.time()) + 60}
    new = {**me("stage"), "id": "id-stage"}
    def asked():
        lines = map(json.loads, open(os.path.join(w.base, "ssh.log")))
        return {l["to"] for l in lines if l["at"] >= since and l["from"] == ADDR["alpha"]}
    def says(*entries):
        r = w.login_from_hotel({"IMKR_HOSTS_TOO": json.dumps(entries), "IMKR_CALLER": "id-hotel"},
                               "ls", "--json")
        assert r.returncode == 0, r.stderr
    says(me("prod"), new)
    assert w.known("id-hotel")[0][0] == "prod" and w.known("id-stage"), w.known("id-hotel")
    since = time.time()
    w.start("alpha")
    pairing.wait_for("alpha asked hotel or prod", lambda: {"prod", ADDR["hotel"]} & asked(), 60)
    time.sleep(3)
    w.stop("alpha")
    went, after = asked(), hosts()
    if {"prod", "stage"} & (went | set(after)) or "hotel" not in after:
        return f"a name from the register led to a host of ssh's config: {went} {after}"
    line = next(l for l in w.imkr("alpha", "hosts").stdout.splitlines() if l.startswith("stage "))
    if "ssh config" not in line:
        return f"imkr hosts does not say why stage is not asked: {line}"
    # Its answer names it hotel again: seen right after the start only.
    def becomes(name):
        says(me(name))
        w.start("alpha")
        try:
            pairing.wait_for(f"hotel is the host {name}",
                             lambda: name in hosts() and not {"hotel", "inn"} - {name} & set(hosts()), 20)
        finally:
            w.stop("alpha")
    becomes("inn")
    # One of ssh's config that is known to be that machine.
    ids = json.load(open(file))
    json.dump({**ids, "den": {"id": "id-hotel"}}, open(file, "w"))
    with open(os.path.join(w.home("alpha"), ".local/state/imkr/hosts"), "a") as f:
        f.write("den\n")
    becomes("den")
    log("a name of ssh's config:", went, after, line)
    return None


def at_two_addresses(w):
    """~/.ssh/config has beta at home, under a name of the user's, and then
    beta logs in over the VPN: no reason to doubt that host."""
    w.reset()
    w.stop("beta")
    try:
        w.forget("beta")
        w.forget("beta", on="hotel")
        w.configure({"lap": {"hostname": "192.168.1.20", "port": 22, "world": "beta"}})
        w.imkr("alpha", "hosts", "add", "lap")
        w.round_on_alpha("beta")
        assert w.known("id-beta") == [("beta", "192.168.1.20", "alice")], w.known("id-beta")
    finally:
        since = time.time()
        w.start("beta")
    pairing.wait_for("beta asked alpha", lambda: w.asked("beta", "alpha", since), 60)
    w.round_on_alpha("beta")
    known, went = w.known("id-beta"), w.goes_to("lap")
    line = next(l for l in w.imkr("alpha", "hosts").stdout.splitlines() if l.startswith("lap "))
    log("at two addresses:", known, went, line)
    good = known == [("beta", ADDR["beta"], "alice")] and set(went) == {"lap"} \
        and "does not count" not in line
    return None if good else f"a host of ssh's config is in doubt: {line}"


def holds_its_answer_back(w, a_host):
    """hotel is asked as beta and answers as beta, but only once the user
    typed where beta is: that answer came from where beta was before. It is
    the host `beta` here, or the register has beta at its address."""
    w.reset()
    w.stop("beta")
    go = os.path.join(w.base, "go")
    lines = lambda file: map(json.loads, open(os.path.join(w.base, file)))
    try:
        w.forget("beta")
        second = new_key(w, "hotel", "second")[1]
        if a_host:
            brought_by_hotel(w, "mallory")
            logs_in_without_imkrs_key(w)
        else:
            w.login_from_hotel({"IMKR_HOSTS_TOO": json.dumps([beta_at_hotel(user="mallory")]),
                                "IMKR_CALLER": "id-hotel"}, "ls", "--json")
        name = "bravo" if a_host else "beta"
        json.dump({"entries": [beta_at_hotel(name=name, key=second)], "id": "id-beta",
                   "until": go}, open(w.plan, "w"))
        since = time.time()
        there = lambda file: any(l["at"] >= since and l["user"] == "mallory" for l in lines(file))
        w.start("alpha")
        pairing.wait_for("alpha asked hotel", lambda: there("ssh.log"), 60)
        w.imkr("alpha", "hosts", "add", "beta", ADDR["beta"], "--user", "alice")
        open(go, "w").close()
        pairing.wait_for("hotel answered", lambda: there("ssh-done.log"), 60)
        time.sleep(3)
        w.stop("alpha")
        key_in, at_once = second in open(w.keys_of_alpha()).read(), w.goes_to("beta")
        w.round_on_alpha("beta")
        known, went = w.known("id-beta"), w.goes_to("beta")
        log("held its answer back:", known, at_once, went, "its key is in:", key_in)
        good = known == [("beta", ADDR["beta"], "alice")] and not key_in \
            and set(at_once) == set(went) == {ADDR["beta"]}
        return None if good else \
            f"an answer from before hosts add counted: {known} {at_once} {went} key {key_in}"
    finally:
        if os.path.exists(go):
            os.remove(go)
        w.start("beta")


def also_behind_a_port(w):
    """beta is a host of ssh's config too, through a port of its own: that is
    no reason to doubt it at the address the user types, nor to keep its key
    out after that."""
    w.reset()
    w.configure({"bj": {"hostname": "10.0.0.7", "port": 2222, "world": "beta"}})
    ids = os.path.join(w.home("alpha"), ".local/state/imkr/machines/ids.json")
    known = json.load(open(ids))
    json.dump({**known, "bj": {"id": "id-beta"}}, open(ids, "w"))
    w.imkr("alpha", "hosts", "add", "bj")
    w.imkr("alpha", "hosts", "add", "beta", ADDR["beta"], "--user", "alice")
    key = " ".join(open(os.path.join(w.home("beta"), ".ssh/imkr-id-beta.pub")).read().split()[:2])
    assert key not in open(w.keys_of_alpha()).read(), "its key did not go"
    w.round_on_alpha("beta")
    w.round_on_alpha("beta")
    key_in = key in open(w.keys_of_alpha()).read()
    log("also behind a port: its key is back:", key_in)
    return None if key_in else "a second way to a machine keeps its key out"


def out_then_mended(w):
    """The user takes hotel out, which is the host `beta` here too, and says
    at once where beta is: that lets not hotel in again, and mends beta."""
    w.reset()
    w.stop("beta")
    w.forget("beta")
    w.forget("beta", on="hotel")
    second = new_key(w, "hotel", "second")[1]
    brought_by_hotel(w, "alice")
    w.round_on_alpha()
    login(w, [beta_at_hotel(user="mallory", key=second)])
    ids = w.state("alpha", "machines/ids.json")
    assert ids["beta"]["id"] == "id-hotel", ids
    w.imkr("alpha", "hosts", "rm", "hotel")
    w.imkr("alpha", "hosts", "add", "beta", ADDR["beta"], "--user", "alice")
    hotel = [e for e in w.state("alpha", "machines/register.json") if e.get("id") == "id-hotel"]
    key_in = second in open(w.keys_of_alpha()).read()
    w.start("beta")
    w.round_on_alpha("beta")
    known, went = w.known("id-beta"), w.goes_to("beta")
    log("taken out, then mended:", hotel, known, went, "its key is in:", key_in)
    good = all(e.get("removed") for e in hotel) and not key_in and set(went) == {ADDR["beta"]} \
        and known == [("beta", ADDR["beta"], "alice")]
    return None if good else f"hosts add mended the wrong machine: {hotel} {known} {went} key {key_in}"


CASES = {what: (lambda w, what=what: attacked(w, what)) for what in ATTACKS}
CASES["a machine behind a port"] = behind_a_port
CASES["holds its answer back"] = lambda w: holds_its_answer_back(w, True)
CASES["holds its first answer back"] = lambda w: holds_its_answer_back(w, False)
CASES["a machine also behind a port"] = also_behind_a_port
CASES["taken out, then mended"] = out_then_mended
CASES["typed wrong first"] = typed_wrong_first
CASES["typed at home, new here"] = lambda w: typed_at_home(w, False)
CASES["typed at home, known here"] = lambda w: typed_at_home(w, True)
CASES["takes a name of ssh's config"] = takes_a_name_of_ssh_config
CASES["takes a name of ssh's config without a host name"] = lambda w: takes_a_name_of_ssh_config(
    w, {"hostname": "prod", "port": 22, "user": "root"}, {"hostname": "stage", "port": 2222})
CASES["a host of ssh's config at another address"] = at_two_addresses
CASES["was beta's name first"] = lambda w: was_first(w, False)
CASES["answered as beta before beta came"] = lambda w: was_first(w, True)
CASES["one machine with two logins"] = two_logins
CASES["two machines behind one address"] = lambda w: behind_one_address(w, False)
CASES["two machines behind one address, one logged in"] = lambda w: behind_one_address(w, True)
CASES["takes beta out and brings another"] = replaced
CASES["beta moves"] = moves
if os.environ.get("IMKR_TEST_OLD"):
    CASES["an old imkr on beta moves"] = moves_with_an_old_imkr
    for what in ["answers with beta at its own address", "answers as beta", "calls itself beta"]:
        CASES[f"heals: {what}"] = lambda w, what=what: heals(w, what)
# How many worlds run side by side.
WORLDS = 10


def side_by_side(names):
    groups = [g for g in (names[i::WORLDS] for i in range(WORLDS)) if g]
    procs = [subprocess.Popen([sys.executable, __file__, "--cases", json.dumps(g)],
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
             for g in groups]
    try:
        done = [p.communicate()[0] for p in procs]
    finally:
        # Stopped half-way, each ends its own worlds.
        for p in procs:
            p.terminate()
    print("\n".join(done), flush=True)
    if any(p.returncode for p in procs):
        raise SystemExit("FAILED, see above")
    log(f"PASS: {len(names)} cases")


def main(names):
    w = World()
    WORLD.append(w)
    w.start("beta")
    w.start("hotel")
    w.round_on_alpha()
    w.keep()
    assert set(w.goes_to("beta")) == {ADDR["beta"]}, "alpha does not reach beta to begin with"
    failed = [wrong for wrong in (CASES[name](w) for name in names) if wrong]
    if failed:
        raise SystemExit("FAILED:\n  " + "\n  ".join(failed))
    log("ok:", ", ".join(names))


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit("stopped"))
    args = sys.argv[1:]
    if args[:1] != ["--cases"]:
        shutil.rmtree(pairing.BASE)
        side_by_side([c for c in CASES if not args or any(a in c for a in args)])
        sys.exit(0)
    try:
        main(json.loads(args[1]))
    finally:
        for w in WORLD:
            for name in w.sessions:
                run(w.worlds, name, "imkr", "-s", w.sessions[name], "kill-server", check=False)
        pairing.cleanup()
