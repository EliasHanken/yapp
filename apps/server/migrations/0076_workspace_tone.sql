-- A workspace's tone (tone.v1): how much of the fun moves by itself in it. The Friends and
-- Gaming templates start on 'play'.
ALTER TABLE workspaces ADD COLUMN tone text NOT NULL DEFAULT 'mixed'
    CHECK (tone IN ('focus', 'mixed', 'play'));
