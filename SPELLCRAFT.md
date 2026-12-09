# Spellcraft: player-built spells

Implemented 2026-12-07 (`common/src/spells.rs`, server `try_cast`, client
`spellcraft_ui.rs`). A spell is **base ability (kind) + power
type + tuning**. Players specialize into power types and build their own
spells from any kind × any power type they have.

## Kinds (base abilities)
Projectile · Cone · Point-blank AoE · **Movement** (dashes, blinks, charges —
the old Dash kind). The old Heal and Shield kinds go:
healing and protection come from the **Holy** and **Defense** power types on
any kind (Projectile + Holy = a bolt that heals the ally it hits; AoE + Defense
= a damage-reduction aura on nearby allies, including yourself).

## Power types
| Type | Effect on what it hits |
|---|---|
| **Power** | Raw instant damage — the most instant damage of any type. |
| **Bleeding** | Less instant damage, plus damage over time (bleed). |
| **Fire** | Instant damage plus damage over time (burn). |
| **Frost** | Instant damage plus a slow. |
| **Holy** | Instant healing (no HoTs for now). |
| **Defense** | Reduces damage taken (a damage-reduction buff). |

These map onto the existing status system: bleed/burn = `DamageOverTime`,
frost = `MoveSpeed`, defense = per-type `DamageTaken < 1`, holy = instant
heal.

**Damage types and resistances:** Power, Bleeding, Fire and Frost are damage
types. Defense works **per type** (a Defense spell protects against the
damage types it's mixed with — e.g. Defense + Fire = fire resistance), and
enemies get **per-type resistances** (e.g. a fire elemental resists Fire).

A spell can **mix several power types** (e.g. Fire + Frost: burn and slow).
Each type's share of the spell scales with your specialization in it.

Examples: Projectile + Bleeding → Bleeding Arrow · + Power → Power Arrow ·
+ Frost → Frostbolt · + Fire → Fireball. Cone + Fire → Flame Breath, AoE + Frost
→ Frost Nova, AoE + Holy → Holy Nova, Movement + Power → Charge, …

## Specialization
A character spends specialization points on power types.
Specializing broadly must be exactly as strong as specializing narrowly, so
returns are **linear**: every point in a type adds the same amount, no
matter how many are already there. Scale per type = `share + 0.1 × points` —
the base is split between a mix's types, the specialization bonus isn't. A specialist's pure-Fire spell and a
generalist's Fire + Frost + Bleeding spell come out at the same total
strength; the generalist trades depth for variety. Players are simply
**given** specialization points: a fixed pool that does not increase (no
levelling or earning for now).

## Tuning with points
Each spell has stats the player can adjust: cast time, instant amount, DoT
(per second, duration), slow (strength, duration), defense (% reduction,
duration), cost, cooldown, and its **shape**: projectile range, AoE radius,
cone width (angle) and reach, movement distance.

Shape is per spell, replacing the shared `CONE_MIN_DOT` and fixed ranges; the
server's hit tests and the client's hit-area wedge both read it, so the wedge
previews shape changes directly.

- Every spell gets a **point budget** (how big it is / whether it grows is
  deferred — a flat placeholder for now).
- **Beneficial** changes spend points (shorter cast time, more instant damage,
  stronger/longer DoT or slow, bigger radius / wider or longer cone / longer
  range, lower cost, shorter cooldown).
- **Drawbacks** give points back (longer cast time, higher cost, longer
  cooldown, smaller radius / narrower or shorter cone / shorter range) — so a
  slow, expensive nuke can hit very hard, or a tight swing can hit harder.
- Each power type sets the baseline and which stats exist (Power has no DoT
  stat; Bleeding's instant damage costs more points; etc.).

## UI
All in the spellbook window (B), button-driven so it works on touch.

**Specialization tab:** one row per power type with `[-] ■■■□□□ [+]` and a
points-left counter.

**Spell builder:**
```
 Kind:   [Projectile] [Cone] [Area] [Movement]
 Types:  [Fire 60%] [Frost 40%] [+ add]     ← only types you've specialized in
 Name:   Frostfire Bolt  (auto, editable)

 Budget  ████████░░  8 / 10 pts
 Cast time   1.5s  [-][+]   (+2 pts if 0.5s)
 Instant     38    [-][+]
 Burn        6/s 4s [-][+]
 Slow        30% 3s [-][+]
 Cost        25    [-][+]   (raising it refunds points)
 Range       30m   [-][+]     (Cone: Width 140° [-][+]  Reach 6m [-][+];
                             Area: Radius 8m [-][+])

 Preview: 38 + 24 over 4s, slows 30%     [Save]
```
- Each +/− shows the points it costs or refunds; the budget bar fills up.
- Live preview of the totals; the hit-area wedge shows on the character while
  editing, so radius / width / reach changes are visible.
- **Save** sends the spell to the server → accepted (appears in the
  spellbook) or rejected (error shown in the builder).

**Spellbook tab:** list of your spells; tap a spell then an action-bar slot to
assign (as now); Edit / Delete; loadout dropdown later.

## Authority
Spells are data, so the server must own them: the client sends a spell
definition, the server checks it fits the budget and the player's
specializations, stores it, and gives it an id. Casting then works exactly as
now (`BeginCast` / `ReleaseCast` with that id); damage/DoT/slow come from the
stored definition instead of the hard-coded `Ability` constants.

## Spellbook and loadouts
Players can create as many spells as they like; 5 go on the action bar.
Swappable loadouts come later. Spells are kept in server memory and reset on
a server restart (no accounts or saving yet).

## Still open
- The spell point budget (size, growth) — flat 10 for now.
- Balancing the per-step values (currently every step = 1 point: ±0.25 s
  cast, ±10% instant, ±15% DoT, ±10% slow, ±5% defense, ±1 s duration, ±5
  cost, +1 s cooldown, range ±5 m/0.5 m/1 m/3 m by kind, cone ±15°).
- Mixing is equal shares only (100 / 50-50 / 33-33-33); no sliders.
