-- Sync sent at most one batch of the rows recorded on a device's first start
-- with sync (they all shared one change number), and each device then counted
-- itself up to date. Every device pulls all of the others' changes once more;
-- merging the same change twice changes nothing.
UPDATE tandem_peers SET pulled_seq = 0;
