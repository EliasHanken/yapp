-- Widgets (M3 slice 6, ADR-0016 section 8): what an app's widget shows in a channel, set
-- by its bot as a checked tree of host components. Gone with the installation or the
-- channel.
CREATE TABLE app_widgets (
    installation_id uuid NOT NULL REFERENCES app_installations (id) ON DELETE CASCADE,
    -- The widget's id in the app's manifest.
    widget_id       text NOT NULL,
    channel_id      uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    content         jsonb NOT NULL,
    rev             bigint NOT NULL DEFAULT 1,
    updated_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (installation_id, widget_id, channel_id)
);
CREATE INDEX app_widgets_by_channel ON app_widgets (channel_id);
