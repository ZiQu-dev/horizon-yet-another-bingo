# Recount of the ledger against main (b27ef54), 2026-12-25

Twenty Haiku agents rechecked the open rows by reading code (no build, no game). Rows still open in their tables:
248 MISSING, 411 PARTIAL, 63 not applicable, 48 marked HIGH. Ledgers overlap, so one gap can be several rows.
Their TOTALS lines are unreliable; the numbers here are counted from the table rows. Only some HIGH rows were
checked again by hand, and several of those were wrong, so treat every other row as unverified.

## Checked and wrong (do not work on these)
- config-options-81 keep inventory: the game rule is set (session.rs:2222, 3893).
- card-a-60, card-a-64 random stat minimums: rolled (objectives.rs `roll_numbers`, called in session.rs).
- resources-31 no starting kit: the configured kit is given at round start (session/round.rs `equip_player`).
- ready-team-reset-35 no "moved to team" line: it is sent (session.rs:3570).

## Main gaps, what a player notices
- Card and score maps are never created: the mod API gives no map id (map-27, mixins-impl-26, docs-04).
- No stats panel in the lobby: pressure plate, armour stand, win streak, favourite team (stats-14, 23, 25, 26).
- One sidebar for everyone: no own-team marker, spectators without a team still see it (sc-02, 21, 26).
- No hover tooltips on the lobby panel tiles (menu-a-14, menu-b-30).
- No "Edit Player Items" and no per-tier item counts in the menu (menu-b-19, menu-a-52).
- Countdown: use and attack are not cancelled (14-13).
- Advancement and death messages still show in the lobby (commands-47; confirmed: no such rule is set).
- `/coords` does not exist although the tutorial book names it (14-49; confirmed).
- Teammates start on the same block (spawn-10; confirmed: they are teleported onto the first member).
- No "Loading terrain" panel while the start waits (spawn-35).
- Keep Playing after a win does not raise the goal (game-32).
- Chat lines have no time prefix or team colour, and the message feed is never sent (scoring-01, 16, 17).
- Objectives: count squares complete on one item, and many challenge squares never appear (card-a-52, resources-24, 25).

## Reported HIGH, not checked
17-client-rest-14, 20, 22, 24; 15-client-hud-63; 16-23; commands-58; 14-11, 21, 22, 78; team_count above 8
(menu-b-25); mixins-impl-09, 71.
