CREATE TABLE IF NOT EXISTS journal_identity (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1), identity_key VARCHAR(36) NOT NULL
);
CREATE TABLE IF NOT EXISTS sequences (
    kind VARCHAR(16) PRIMARY KEY, last_id BIGINT NOT NULL,
    removed BIGINT NOT NULL DEFAULT 0, CHECK (removed>=0 AND removed<=last_id)
);
CREATE TABLE IF NOT EXISTS batches (
    id BIGINT PRIMARY KEY, time BIGINT NOT NULL, operator VARCHAR(128) NOT NULL,
    operator_uuid VARCHAR(128) NOT NULL, source BIGINT,
    FOREIGN KEY (source) REFERENCES batches(id)
);
CREATE TABLE IF NOT EXISTS queued (
    batch BIGINT PRIMARY KEY, uuid VARCHAR(128) NOT NULL UNIQUE,
    FOREIGN KEY (batch) REFERENCES batches(id)
);
CREATE TABLE IF NOT EXISTS edits (
    id BIGINT PRIMARY KEY, time BIGINT NOT NULL, player VARCHAR(128) NOT NULL,
    uuid VARCHAR(128) NOT NULL, world VARCHAR(512) NOT NULL, x BIGINT NOT NULL,
    y BIGINT NOT NULL, z BIGINT NOT NULL, action VARCHAR(16) NOT NULL CHECK(action IN
        ('place','break','natural','explosion','container','inventory','drop','pickup','death','merge','hopper',
        'chat','command','session','username','kill','interact','sign','spawn','piston','manage')),
    unconfirmed INTEGER NOT NULL DEFAULT 0 CHECK(unconfirmed IN (0,1)),
    receipt VARCHAR(36) UNIQUE, detail TEXT, block VARCHAR(512),
    before_state TEXT, after_state TEXT, rolled_by BIGINT,
    loot_count INTEGER NOT NULL DEFAULT 0, CHECK (loot_count=0 OR
        (action IN ('break','natural','explosion') AND loot_count>=-1)),
    FOREIGN KEY (rolled_by) REFERENCES batches(id),
    CHECK ((action IN ('chat','command','session','username','kill','interact','spawn','piston','manage')
            AND detail IS NOT NULL AND before_state IS NULL AND after_state IS NULL AND rolled_by IS NULL)
        OR (action IN ('container','inventory','drop','pickup','death','merge','hopper') AND before_state IS NULL AND after_state IS NULL)
        OR (action IN ('place','break','natural','explosion','sign') AND block IS NOT NULL
            AND before_state IS NOT NULL AND after_state IS NOT NULL
            AND (action <> 'sign' OR detail IS NOT NULL)))
);
CREATE TABLE IF NOT EXISTS resource_hits (
    edit BIGINT NOT NULL, resource VARCHAR(512) NOT NULL, actor VARCHAR(128) NOT NULL,
    world VARCHAR(512) NOT NULL, time BIGINT NOT NULL,
    kind INTEGER NOT NULL CHECK(kind IN (1,2,3)),
    visibility INTEGER NOT NULL CHECK(visibility IN (0,1,2)),
    PRIMARY KEY(edit,resource), FOREIGN KEY (edit) REFERENCES edits(id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS members (
    batch BIGINT NOT NULL, edit BIGINT NOT NULL,
    done INTEGER CHECK(done IN (0,1)), PRIMARY KEY(batch,edit),
    FOREIGN KEY (batch) REFERENCES batches(id), FOREIGN KEY (edit) REFERENCES edits(id)
);
CREATE TABLE IF NOT EXISTS item_slots (
    edit BIGINT NOT NULL, owner VARCHAR(740) NOT NULL,
    store_kind VARCHAR(16) NOT NULL, container VARCHAR(512),
    personal INTEGER NOT NULL CHECK(personal IN (0,1)),
    slot INTEGER NOT NULL CHECK(slot >= 0),
    x BIGINT NOT NULL, y BIGINT NOT NULL, z BIGINT NOT NULL,
    before_item VARCHAR(512), after_item VARCHAR(512), before_data TEXT, after_data TEXT,
    before_count INTEGER, after_count INTEGER,
    CHECK ((before_data IS NULL) = (before_item IS NULL)),
    CHECK ((after_data IS NULL) = (after_item IS NULL)),
    CHECK (before_data IS NOT NULL OR after_data IS NOT NULL),
    PRIMARY KEY(edit,owner,slot), FOREIGN KEY (edit) REFERENCES edits(id)
);
CREATE TABLE IF NOT EXISTS transfer_holds (
    participant VARCHAR(36) PRIMARY KEY, edit BIGINT NOT NULL, token VARCHAR(36) NOT NULL,
    side INTEGER NOT NULL CHECK(side >= 0 AND side < 64),
    delivering INTEGER NOT NULL DEFAULT 0 CHECK(delivering IN (0,1)),
    settled INTEGER NOT NULL DEFAULT 0 CHECK(settled IN (0,1)), batch BIGINT, rescue TEXT, witness VARCHAR(36),
    UNIQUE(edit,side), UNIQUE(token,side),
    FOREIGN KEY (edit) REFERENCES edits(id), FOREIGN KEY (batch,edit) REFERENCES members(batch,edit)
);
CREATE TABLE IF NOT EXISTS transfer_repairs (
    token VARCHAR(36) NOT NULL, participant VARCHAR(36) NOT NULL,
    edit BIGINT NOT NULL, claimed_at BIGINT NOT NULL, witness VARCHAR(36) NOT NULL,
    PRIMARY KEY(token,participant,witness)
);
CREATE TABLE IF NOT EXISTS profiles (
    uuid VARCHAR(128) PRIMARY KEY, name VARCHAR(128) NOT NULL, world VARCHAR(512) NOT NULL,
    captured BIGINT NOT NULL, revision BIGINT NOT NULL, protected INTEGER NOT NULL,
    inventory TEXT NOT NULL, ender TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS offline_changes (
    uuid VARCHAR(128) PRIMARY KEY, revision BIGINT NOT NULL,
    actor VARCHAR(128) NOT NULL, actor_uuid VARCHAR(128) NOT NULL,
    ender INTEGER NOT NULL, desired TEXT NOT NULL,
    FOREIGN KEY (uuid) REFERENCES profiles(uuid)
);
