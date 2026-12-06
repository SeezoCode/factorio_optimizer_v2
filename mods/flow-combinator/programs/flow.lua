-- The flow program: one combinator beside each machine runs the machine by the factory's plan, from what is on its
-- wires. (The rules of the factory-flow mod, mods/factory-flow, with a wire for every reading and every action.)
--
-- Wires. Red, in and out: the machine's own network (the machine reading its contents, with what is in the craft,
-- its "working" signal and its "recipe finished" pulse; the machine and its inserters reading their enable signals
-- from the combinator). Green, in and out: the factory's bus over the poles. The combinator takes its own output out
-- of what it reads, so on the bus it sees the other combinators' sums.
--
-- The bus. A channel per (item, belt network), (fluid, pipe network) and (item, machine handing it over), each one
-- signal packing three counts of 10 bits: users there waiting for the item (bits 0-9), of them those behind their own
-- plan (10-19), makers there standing full with the item stuck in them (20-29). And per item one signal packing the
-- loop's users short of it (0-9) and users anywhere behind their plan waiting for it (10-19). An overflow port's
-- signal is above 0 while a maker onto its belt asks for it to open.
--
-- params (set by the check from the plan, see mods/factorio-optimizer-verify/control.lua, params.circuit):
--   go: the machine's enable signal (it works while go > 0); W: its working signal; F: the counted key of its
--   recipe-finished pulse; target, free (it makes a target, or nothing here can steer it: it always works);
--   crafts: planned crafts a second; rule settings: stock, ahead, rate_cap, slack, quota_factor, quota_window,
--   loop_window, fill (the rate cap gives way to a user behind its plan);
--   ings: { k = signal key, amt, take (planned intake a second), fuel, ch = { channel keys it takes from },
--           agg = per-item key, loop_in, loop_out, ins = { inserter signal keys bringing it } }
--   prods: { k, amt, limit (held this many it stands full), used, main (what it was planned for), back (it also
--           takes this many back: its own exits wait for twice that), agg,
--           outs = { { ch = channel key or nil, ins = { inserter keys }, only = this inserter carries only this item,
--                      exit = it leads away from the machine's own return, port = overflow port signal or nil } },
--           hands = { channel keys of machines it hands to } }
-- mem: the machine's history (crafts, intake) and its last decision.

local F10 = 1024
local function field(v, i) return math.floor(v / F10 ^ i) % F10 end

return function(ctx)
  local p, mem, R, G = ctx.p, ctx.mem, ctx.red, ctx.green
  local tick = ctx.tick
  local red, green = {}, {}
  local function bus(k) return G[k] or 0 end
  local function put(k, v) if k and v ~= 0 then green[k] = (green[k] or 0) + v end end

  local crafts = ctx.count[p.F] or 0
  local working = (R[p.W] or 0) > 0
  local was_on = mem.on ~= false
  if not mem.t0 then mem.t0, mem.c0, mem.hist, mem.lhist = tick, crafts, {}, {} end

  -- History: crafts every 10 seconds, kept for the longest window.
  local h = mem.hist
  local keep = math.max(p.quota_window or 1800, p.loop_window or 1800, 600) * 60
  -- (Long enough for the rate cap's window too: cap_n planned crafts.)
  local cn = p.cap_n or 3
  if p.crafts and p.crafts > 0 and p.crafts * 600 < cn then keep = math.max(keep, math.min(cn / p.crafts, 14400) * 60) end
  for _, g in pairs(p.ings) do
    if g.take and g.take > 0 and g.amt and g.amt > 0 and (g.take / g.amt) * (p.quota_window or 1800) < 3 then
      keep = math.max(keep, math.min(3 * g.amt / g.take, 14400) * 60)
    end
  end
  -- (At most about 240 entries: every 10 seconds, or coarser over a long window.)
  local step = math.max(600, math.ceil(keep / 240))
  if #h == 0 or tick - h[#h].t >= step then h[#h + 1] = { t = tick, c = crafts } end
  while #h > 2 and tick - h[2].t > keep do table.remove(h, 1) end
  local function made_since(sec)
    local from = h[1]
    for i = #h, 1, -1 do if tick - h[i].t >= sec * 60 then from = h[i]; break end end
    return crafts - from.c, (tick - from.t) / 60
  end

  local behind = false
  if p.crafts and p.crafts > 0 then
    -- (A slow machine, planned for under three crafts in ten minutes, behind over the time three take, four hours at
    -- most, as its rate cap: py2's pack, 0.68 crafts in ten minutes, was ahead after every craft, its flask makers
    -- stood at their cap while it waited, and it made 1-3 an hour of its 4. params.behind_slow.)
    local bwin = 600
    if p.behind_slow == true and p.crafts * 600 < 3 then bwin = math.min(3 / p.crafts, 14400) end
    local made, span = made_since(bwin)
    behind = span < 60 or made < p.crafts * span
  end
  -- (Waited on in the last seconds by a user behind its own plan: behind too, so the leave passes up the chain to the
  -- makers of what the pack's chain lacks, however far ahead of its own plan each of them is.)
  -- (Not past fb_cap times its own plan, when set: a maker that far ahead has made plenty, and what its user still
  -- lacks went elsewhere. Logistic's rich-dust separation ran at 34x its plan, passed "behind" to the rich dust,
  -- and rare-earth beneficiation ran at 200-500x for it, its rare-earth mud voided, taking sulfuric acid and the
  -- cyanic acid the guar-seed loop's meat makes in the end. Its window and slack as the rate cap's. params.fb_cap.)
  if mem.fb and tick - mem.fb <= (p.fb_ticks or 180) then
    local inherit = true
    -- (From fb_cap_after seconds after the cell's first run, when set: with fb_cap 4 from the start logistic made 3-4
    -- packs an hour in hours 2-5 while its belts and stocks filled, 84-87% of plan over 12 h on two seeds.)
    if p.fb_cap and p.fb_cap > 0 and p.crafts and p.crafts > 0 and (tick - mem.t0) / 60 >= (p.fb_cap_after or 0) then
      local win, slack = 600, p.slack or 3
      if p.crafts * 600 < 3 then win, slack = math.min(3 / p.crafts, 14400), 1 end
      local made, span = made_since(win)
      if made > p.crafts * span * p.fb_cap + slack then inherit = false end
    end
    if inherit then behind = true end
  end

  -- What it is short of. A machine we switched off waits for nothing (its ingredients' makers should not run for it),
  -- unless it keeps a stock (rule: stock crafts' worth, switched off or not).
  local short, want = {}, {}
  for _, g in pairs(p.ings) do
    local held = R[g.k] or 0
    local need = g.fuel and 1 or g.amt
    if held < need and (was_on or p.free) and not working then short[g.k] = true end
    if p.stock and p.stock > 0 and held < p.stock * need then want[g.k] = true end
    if p.ahead and p.ahead > 1 and working and held < p.ahead * need then want[g.k] = true end
    -- (Loop keep: a loop's own user asks while it holds less than that many crafts' worth, on or off.)
    if g.loop_in and p.loop_keep and p.loop_keep > 0 and held < p.loop_keep * need then want[g.k] = true end
    if short[g.k] then want[g.k] = true end
  end

  -- Full: not working with a product at its limit.
  local full = false
  if not working then
    for _, q in pairs(p.prods) do if not q.catalyst and (R[q.k] or 0) >= q.limit then full = true end end
  end
  -- (Since when it stands full, for relief_keep.)
  if full then mem.full_since = mem.full_since or tick else mem.full_since = nil end

  -- Quotas: an ingredient taken over the quota window more than its planned intake x factor plus two crafts (a
  -- slow user, planned for under three crafts in the window: over the time three take, at most 4 h, plus one craft).
  -- Not a catalyst the recipe gives back as much of as it takes.
  local over = {}
  if p.quota_factor and p.quota_factor > 0 then
    for _, g in pairs(p.ings) do
      if g.take and g.take > 0 and not g.given then
        local win, qslack = p.quota_window or 1800, 2
        local cps = g.take / g.amt
        if cps * win < 3 then win, qslack = math.min(3 / cps, 14400), 1 end
        local made, span = made_since(win)
        if made * g.amt > g.take * span * p.quota_factor + qslack * g.amt then over[g.k] = true end
      end
    end
  end

  -- On the bus: waiting, behind and pushing.
  for _, g in pairs(p.ings) do
    -- (A user the loop holds back does not wait meanwhile, so that its makers send the item to the loop's belt:
    -- py2's fish breeder kept sending 62% of its fish to the renderers' belt, their inserters held, while the
    -- fish-egg breeder on its other belt starved and the fish loop died. params.loop_quiet.)
    local quiet = p.loop_quiet == true and g.loop_out and field(bus(g.agg), 0) > 0
    -- (Over its quota, it asks for nothing more, when set: an over-quota user kept asking, its makers kept making,
    -- and logistic's animal web ran at 2-4.5 times its plan (caged mukmoux 349%, bonemeal 363%, mukmoux food 454%),
    -- draining one loop after another (sap trees, then guar seeds) until the pack stopped at hours 7-9.
    -- params.quota_hold.)
    local held_q = p.quota_hold == true and over[g.k]
    -- (Short of a catalyst it gets back, it waits as one behind its plan, when set: without it the machine cannot
    -- work at all, whatever its plan. Logistic's mukmoux renderers, at twice their plan, ran out of speakers: the
    -- relief exits took 130-138 of the 1-3 that went round in 12 h, and the speaker maker, held to 1.5x its plan of
    -- 0.7 an hour, made 49-63; the mukmoux web stopped at hour 10 (the model, seed 2). params.catalyst_fill.)
    local cbehind = behind or (p.catalyst_fill == true and g.given)
    if want[g.k] and not quiet and not held_q then
      for _, c in pairs(g.ch) do put(c, 1 + ((short[g.k] and cbehind) and F10 or 0)) end
    end
    -- (Quotas: one short of the item and within its own quota counts as waiting for it: those over theirs give way.
    -- One over its quota never counts: two users over theirs held each other, logi_c1's gear and stick makers.)
    -- (Under quota_fluid_off a fluid's user outside its loop counts too: see the rule at the inserters below.)
    local fq = p.quota_fluid_off == true and g.k:sub(1, 6) == "fluid/"
    if short[g.k] and not over[g.k] and not (g.loop_out and field(bus(g.agg), 0) > 0 and not fq) then put(g.agg, F10) end
    -- (A loop's own user short of its item, and below its plan over the loop window: the loop comes first. Short or
    -- holding less than its keep, on or off: py2's fish-egg breeder stood off 45% of the time, the renderers took
    -- every fish meanwhile, and the fish loop died when its starters stopped.)
    local held_g = R[g.k] or 0
    local keep_low = p.loop_keep_first == true and p.loop_keep and p.loop_keep > 0 and held_g < p.loop_keep * (g.fuel and 1 or g.amt)
    -- (Loop keep short, when set: one holding less than its keep marks the loop short whatever its plan: py2's
    -- fish-egg breeder ran at 123% of its plan with 8-11 fish, never below plan, so the fish loop never read short
    -- and its outside users (renderers at 164-183% of plan) drained it at hour 8. params.loop_keep_short.)
    local keep_short = p.loop_keep_short == true and p.loop_keep and p.loop_keep > 0 and held_g < p.loop_keep * (g.fuel and 1 or g.amt)
    if g.loop_in and keep_short and g.take and g.take > 0 then
      put(g.agg, 1)
    elseif g.loop_in and (short[g.k] or keep_low) and g.take and g.take > 0 then
      local made, span = made_since(p.loop_window or 1800)
      if made * g.amt < g.take * span then put(g.agg, 1) end
    end
  end
  if full then
    for _, q in pairs(p.prods) do
      -- (Not a product that only listens: what it holds of it is its own ingredient too.)
      if (R[q.k] or 0) > 0 and not q.listen then
        for _, o in pairs(q.outs) do if o.ch then put(o.ch, F10 * F10) end end
        for _, c in pairs(q.hands or {}) do put(c, F10 * F10) end
      end
    end
  end

  -- Pull: on while a user it serves waits, or a full maker upstream pushes what it takes.
  local wanted = p.target or p.free or false
  -- (mem.why: what decided, for diagnostics only: target, free, wait <product>, hand <product>, push <ingredient>,
  -- cap, idle)
  local why = p.target and "target" or (p.free and "free" or nil)
  local for_behind, for_behind_main = false, false
  local main_asked = false
  for _, q in pairs(p.prods) do
    for _, o in pairs(q.outs) do
      if o.ch then
        local v = bus(o.ch)
        if field(v, 0) > 0 and q.used then wanted = true; why = why or ("wait " .. q.k); if q.main then main_asked = true end end
        if field(v, 1) > 0 then for_behind = true; if q.main then for_behind_main = true end end
      end
    end
    for _, c in pairs(q.hands or {}) do
      local v = bus(c)
      if field(v, 0) > 0 then wanted = true; why = why or ("hand " .. q.k); if q.main then main_asked = true end end
      if field(v, 1) > 0 then for_behind = true; if q.main then for_behind_main = true end end
    end
  end
  if not wanted then
    for _, g in pairs(p.ings) do
      for _, c in pairs(g.ch) do if field(bus(c), 2) > 0 then wanted = true; why = why or ("push " .. g.k) end end
    end
  end
  -- (A machine planned for the gain of its own ingredient keeps to its plan while behind it, whoever asks: py2's
  -- oleochemicals from skin, planned for its bacteria-1 (10 in, 11 out), ran when its oleochemicals were asked for,
  -- 56 crafts in 9 h of the 281 planned, and the loop's gain never covered resilin's use. params.gain_keep.)
  -- (params.gain_keep_fluid: fluids only, which no inserter rule can manage: with items too (a moss farm's coarse)
  -- logistic fell to 49% on one seed of three in the model.)
  if not wanted and (p.gain_keep == true or p.gain_keep_fluid == true) and behind then
    for _, q in pairs(p.prods) do
      if q.listen and q.main and (p.gain_keep == true or q.k:sub(1, 6) == "fluid/") then wanted = true; why = "gain " .. q.k end
    end
  end
  -- (A machine with no ingredients keeps to its plan, asked or not, when set: it costs nothing, and a loop may need it.
  -- Logistic's sap extractor (sap-mk03, no inputs, 2.4 crafts/h) closes the sap-seed loop: a mulched tree gives back
  -- about 5 seeds' worth and a new tree takes 6. It stood idle while the mulch flooded its channel, and the trees ran
  -- out at hours 4-8. params.free_keep.)
  if not wanted and p.free_keep == true and #p.ings == 0 and p.crafts and p.crafts > 0 then
    local kwin = 600
    if p.crafts * 600 < 3 then kwin = math.min(3 / p.crafts, 14400) end
    local made, span = made_since(kwin)
    if made < p.crafts * span then wanted = true; why = "free keep" end
  end
  -- (A machine planned at busy_free of its speed or more keeps on, asked or not, when set: its belt backing up is what
  -- stops it. py3's methanol from syngas takes copper plate from two furnaces some 350 tiles off, planned at 97% of
  -- their speed; they ran only while it stood short, its plates a minute's belt away, and made 44% of their plan, the
  -- methanol 43%, acrylic and the pack about half. params.busy_free; params.util, the planned share of its speed.)
  if not wanted and p.busy_free and p.busy_free > 0 and p.util and p.util >= p.busy_free then wanted = true; why = "busy" end
  -- Rate cap: no faster than rate_cap times its plan over ten minutes (plus slack crafts), unless a user behind its
  -- own plan waits for it (fill).
  if for_behind then mem.fb = tick end
  if wanted and not p.target and p.rate_cap and p.rate_cap > 0 and p.crafts and p.crafts > 0 then
    -- (Cap slow: a machine planned for fewer than three crafts in ten minutes is capped over the time three planned
    -- crafts take, four hours at most, plus one craft.)
    -- (cap_n: with it, a machine planned for fewer than cap_n crafts in ten minutes is capped over the time cap_n
    -- planned crafts take, plus one craft: slack 3 in ten minutes let a machine planned for five there run at 160%.)
    local cn = p.cap_n or 3
    local win, slack = 600, p.slack or 3
    if p.cap_slow ~= false and p.crafts * 600 < cn then win, slack = math.min(cn / p.crafts, 14400), 1 end
    local made, span = made_since(win)
    -- (Fill for a by-product only up to fill_cap times the plan: chem's melamine, planned at 0.0001 crafts/s, made
    -- CO2 and sludge on the side and ran at 150 times its plan for an acetic acid plant behind on CO2, on scarce
    -- ammonia. Without the fill for by-products logistic fell to half in the model.)
    -- (Fill for the main product only up to fill_cap_main times the plan, when set: chem's melamine maker, planned at
    -- 0.0001 crafts/s, shares a channel with plastic from melamine (0.43/s); while that user was behind it ran at 177
    -- times its plan, on the cyanic acid and ammonia the pack's cobalt extract waited for. params.fill_cap_main.)
    local fcm = p.fill_cap_main or 0
    -- (Only from fill_cap_after seconds after the cell's first run, when set: the first hours fill belts and stocks,
    -- and logistic capped from the start made 3, 2, 2, 3 packs an hour where it made 7, 7, 8 uncapped.)
    -- (Counted only from then: a window reaching back into the warm-up held slow machines, whose window is up to 4 h,
    -- for hours after the cap began: logistic made 1-2 packs in its hour 2 on each seed.)
    local fmade, fspan = made, span
    if p.fill_cap_after then
      local since = (tick - mem.t0) / 60 - p.fill_cap_after
      if since < 0 then fcm = 0 elseif since < win then fmade, fspan = made_since(math.max(since, 60)) end
    end
    local over_main = fcm > 0 and fmade > p.crafts * fspan * fcm + slack
    local fill = p.fill and ((for_behind_main and not over_main) or (for_behind and not for_behind_main
      and not (p.fill_cap and p.fill_cap > 0 and made > p.crafts * span * p.fill_cap + slack)))
    if made > p.crafts * span * p.rate_cap + slack and not fill then wanted = false; why = "cap" end
  end
  -- (Asked only for its by-products, no faster than byproduct_cap times its plan and no fill, when set: logistic's
  -- sap-tree mulch, its saps dumped by the relief exits, ran at 3-7 times its plan for its fertilizer, biomass and
  -- seeds, each craft a sap tree of the loop, until the trees ran out at hour 4.5. params.byproduct_cap.)
  if wanted and not p.target and not main_asked and p.byproduct_cap and p.byproduct_cap > 0 and p.crafts and p.crafts > 0
      and (why or ""):sub(1, 5) == "wait " then
    local win, slack = 600, p.slack or 3
    if p.crafts * 600 < 3 then win, slack = math.min(3 / p.crafts, 14400), 1 end
    local made, span = made_since(win)
    if made > p.crafts * span * p.byproduct_cap + slack then wanted = false; why = "by cap" end
  end
  -- (A user of a loop's item from outside the loop runs at most loop_out_cap times its plan, no fill, when set: the loop
  -- breeds its item at its plan's rate, and logistic's starch took guar seeds at up to 4.5 times its plan for mukmoux
  -- food; the 7,349 seeds handed out in the warm-up covered the loss until hour 8, then the loop died (sap trees the
  -- same way). params.loop_out_cap.)
  if wanted and not p.target and p.loop_out_cap and p.loop_out_cap > 0 and p.crafts and p.crafts > 0 then
    local lo = false
    -- (Only while that loop's own users wait, when params.loop_out_short is set: outside users then take the loop's
    -- surplus freely but not its seed. Capped all along, py2's agar (seaweed, steam) and hot-air maker (pressured air)
    -- on the pack's chain stood at the cap while the pack waited on them (the model, 82.1% with the fish loop held).)
    for _, g in pairs(p.ings) do if g.loop_out and (p.loop_out_short ~= true or field(bus(g.agg), 0) > 0) then lo = true end end
    if lo then
      local win, slack = 600, p.slack or 3
      if p.crafts * 600 < 3 then win, slack = math.min(3 / p.crafts, 14400), 1 end
      local made, span = made_since(win)
      if made > p.crafts * span * p.loop_out_cap + slack then wanted = false; why = "loop-out cap" end
    end
  end
  -- (A target over target_cap times its plan in the last hour waits, when set: its port takes the plan and no more,
  -- and logistic's pack, uncapped, ran at 130% of plan, pulling the animal loop to twice its plan and the sap-tree
  -- mulch to 3-7 times, until the trees ran out at hour 4.5 and the pack stopped at hour 7. params.target_cap.)
  if p.target and p.target_cap and p.target_cap > 0 and p.crafts and p.crafts > 0 then
    local made, span = made_since(3600)
    -- (params.target_cap_slack: the crafts over the cap it may make in the hour, default 1. Py science 2's pack, planned at
    -- 4.1 crafts an hour, ran 122-171% of plan in hours 0-6 under target_cap 1.1 with the one craft's slack, drew its
    -- chains down and made 2-3 an hour at the end (the model, seed 4).)
    if span >= 600 and made > p.crafts * span * p.target_cap + (p.target_cap_slack or 1) then wanted = false; why = "target cap" end
  end
  local on = wanted
  mem.on = on
  mem.why = why or "idle"
  if on then red[p.go] = 1 end

  -- Inserters bringing items: quotas and loop first hold them.
  local hold = {}
  for _, g in pairs(p.ings) do
    local held_back = false
    local a = bus(g.agg)
    -- (Held for the loop at most loop_hold_s seconds in a row, when set, until the loop's users are no longer short:
    -- logistic's cottongut pup maker, the loop's own user, held 3 of the 4 cottongut a craft takes while its belt got
    -- none (423 lay packed on two other belts), so the cottongut seeds for the pack's sarcorus, outside the loop, stood
    -- held from hour 5 and the pack stopped at hour 7 (the model, seed 25). params.loop_hold_s.)
    local lh = g.loop_out and field(a, 0) > 0
    if p.loop_hold_s then
      mem.lh = mem.lh or {}
      if lh then
        mem.lh[g.k] = mem.lh[g.k] or tick
        if tick - mem.lh[g.k] > p.loop_hold_s * 60 then lh = false end
      else
        mem.lh[g.k] = nil
      end
    end
    if lh then held_back = true end
    -- (Not what a full maker pushes to it: taking that stops no one behind.)
    if not held_back and over[g.k] and field(a, 1) > 0 then
      local pushed = false
      for _, c in pairs(g.ch) do if field(bus(c), 2) > 0 then pushed = true end end
      if not pushed then held_back = true end
    end
    -- (A user outside a loop takes the loop's item only while it holds less than a craft's worth: py2's xyhiphoe
    -- pool held 30 fish eggs, two crafts' worth, while the fish loop stood still short of 3. params.loop_out_one.)
    if not held_back and p.loop_out_one == true and g.loop_out and (R[g.k] or 0) >= (g.fuel and 1 or g.amt) then held_back = true end
    if held_back then for _, s in pairs(g.ins) do hold[s] = true end end
    -- (A fluid has no inserters to hold: a user outside a fluid loop the loop holds back stops instead. py2's resilin
    -- took bacteria-1 from the segment of oleochemicals from skin, which gains 1 a craft (0.0087/s planned against
    -- resilin's 0.0083/s), and the loop died at hour 7. params.loop_fluid_off.)
    if held_back and p.loop_fluid_off == true and g.k:sub(1, 6) == "fluid/" and g.loop_out and red[p.go] then
      red[p.go] = nil; mem.on = false; mem.why = "loop " .. g.k
    end
    -- (A user over its quota of a fluid stops while another within its quota is short of it, inside the fluid's loop
    -- or not: logistic's rare-earth beneficiation, rare-earth slurry and nickel pulp took sulfuric acid at 100-380
    -- times their plan off the one pipe network, processed ash stood short at 74% of its plan, and its "behind"
    -- lifted the caps of the acid maker, the chromium and the chromite sand it needs, and the rare-earth chain that
    -- makes the sand, which took the acid again; the cyanic acid the rare-earth chain took drew meat, the mukmoux web
    -- and the guar seeds after it. The acid counts as a loop item there (acid, rare earths, chromite sand, chromium,
    -- acid), and processed ash, outside it, never counted as waiting while a loop user was short. Not what a full
    -- maker pushes to it. params.quota_fluid_off.)
    if p.quota_fluid_off == true and g.k:sub(1, 6) == "fluid/" and over[g.k] and field(a, 1) > 0 and red[p.go] then
      local pushed = false
      for _, c in pairs(g.ch) do if field(bus(c), 2) > 0 then pushed = true end end
      if not pushed then red[p.go] = nil; mem.on = false; mem.why = "quota " .. g.k end
    end
  end

  -- Plan shares: per product put onto belts with a counter each (o.share, o.cnt), a balance per belt: its share of all
  -- carried since the last look, less what it carried; behind above zero, ahead below minus 16 (a hand), at most 64.
  -- A belt where a user waits takes it, unless it is ahead while another waiting one is behind; a belt nobody waits on
  -- is held while another waits, or while it is ahead and another is behind. Free: not held by us and moved in the
  -- last 5 seconds, or held (it could not move).
  local share_hold = {}
  mem.sh = mem.sh or {}
  for _, q in pairs(p.prods) do
    local grp = {}
    for i, o in pairs(q.outs) do if o.share and o.cnt then grp[#grp + 1] = { i = i, o = o } end end
    -- (params.share_hands: what the machine hands straight to machines beside it is a member too, its share q.hshare:
    -- all it made, less what the belts carried, went by hand or still waits in it. Chem's optical fibre maker gave
    -- half its fibre to a belt planned for 17% of it while the pack it hands to stood short.)
    local hs = p.share_hands == true and q.hshare and q.hshare > 0
    if #grp >= 2 or (hs and #grp >= 1) then
      local st = mem.sh[q.k] or {}
      mem.sh[q.k] = st
      local d = 0
      for _, x in pairs(grp) do
        x.c = R[x.o.cnt] or 0
        local s = st[x.i]
        if not s then s = { seen = x.c, bal = 0, moved = tick }; st[x.i] = s end
        x.s = s
        d = d + (x.c - s.seen)
      end
      local wait_behind_free, behind_free, wait_free = false, false, false
      if hs then
        local hst = st.hand
        if not hst then hst = { cr = crafts, bal = 0 }; st.hand = hst end
        local made = (crafts - hst.cr) * (q.hamt or 1)
        hst.cr = crafts
        hst.bal = math.min(hst.bal + q.hshare * made - (made - d), 64)
        d = made
        local hwait = false
        for _, c in pairs(q.hands or {}) do if field(bus(c), 0) > 0 then hwait = true end end
        if hwait then wait_free = true; if hst.bal > 0 then wait_behind_free = true end end
        if hst.bal > 0 then behind_free = true end
      end
      for _, x in pairs(grp) do
        local s = x.s
        if x.c ~= s.seen then s.moved = tick end
        s.bal = math.min(s.bal + x.o.share * d - (x.c - s.seen), 64)
        s.seen = x.c
        x.free = s.held or (tick - s.moved) < 300
        x.wait = x.o.ch ~= nil and field(bus(x.o.ch), 0) > 0
        x.behind, x.ahead = s.bal > 0, s.bal < -16
        if x.free and x.wait then wait_free = true; if x.behind then wait_behind_free = true end end
        if x.free and x.behind then behind_free = true end
      end
      for _, x in pairs(grp) do
        local h
        -- (Strict, when set: a belt nobody waits on that is ahead of its share is held even while no other belt is
        -- free to take: the product stays in the maker. Logistic's battery maker gave its 3% belt (to an
        -- electronic-circuit maker, past a 30-tile underground) 0.0027 batteries/s whenever the pack's belt stood
        -- backed up; that belt held 45 batteries by hour 2.4 and the pack ran short of them from hour 5.
        -- Belts to a port only (no channel) keep the old rule. params.share_strict.)
        local strict = p.share_strict == true and x.o.ch ~= nil
        if x.wait then h = x.ahead and wait_behind_free else h = wait_free or (x.ahead and (behind_free or strict)) end
        share_hold[x.o] = h
        x.s.held = h
      end
    end
  end

  -- Inserters putting products out: shares by who waits, a machine's own items first, and the overflow ports.
  for _, q in pairs(p.prods) do
    local held = R[q.k] or 0
    local any_wait = false
    for _, o in pairs(q.outs) do if o.ch and field(bus(o.ch), 0) > 0 then any_wait = true end end
    -- (Loop first at the maker: while the loop's own users are short of the item and one waits on a belt of the loop
    -- (o.loop: a loop user takes from it), the other belts get none: py2's fish breeder gave the loop's belt its 38%
    -- share while the fish-egg breeder starved. params.loop_route.)
    local loop_first = false
    if p.loop_route == true and q.agg and field(bus(q.agg), 0) > 0 then
      for _, o in pairs(q.outs) do if o.loop and o.ch and field(bus(o.ch), 0) > 0 then loop_first = true end end
    end
    for _, o in pairs(q.outs) do
      if o.only and loop_first and not o.loop then for _, s in pairs(o.ins) do hold[s] = true end end
      if o.only then
        if share_hold[o] ~= nil then
          if share_hold[o] then for _, s in pairs(o.ins) do hold[s] = true end end
        elseif any_wait and o.ch and field(bus(o.ch), 0) == 0 then for _, s in pairs(o.ins) do hold[s] = true end end
        -- (A belt no machine takes the item from (it leads to a port only) gets it only while the machine stands
        -- full of it: logi_c1's water barrel filler put 122 barrels onto its belt to a port, out of the barrel ring.)
        if not o.ch and not q.burnt and held < q.limit and q.used then for _, s in pairs(o.ins) do hold[s] = true end end
        if q.back and o.exit and held < 2 * q.back then for _, s in pairs(o.ins) do hold[s] = true end end
      end
      -- (Relief: this product at its limit stops the machine while another product it is used for is short and
      -- asked for: the port past this belt's users opens.)
      if o.port and held >= q.limit then
        for _, q2 in pairs(p.prods) do
          if q2 ~= q and q2.used and (R[q2.k] or 0) < q2.limit then
            local asked = false
            for _, o2 in pairs(q2.outs) do if o2.ch and field(bus(o2.ch), 0) > 0 then asked = true end end
            for _, c in pairs(q2.hands or {}) do if field(bus(c), 0) > 0 then asked = true end end
            if asked then green[o.port] = 1 end
          end
        end
        if p.none_used then green[o.port] = 1 end
      end
    end
  end
  -- (Relief exits keep what a user waits for: the product's own signal far below zero on the machine's red wire, so
  -- the exit's decider ("P at its limit and Q under its own") does not see P at its limit. Logistic's guar separation
  -- dumped 7,044 of its 15,350 guar seeds while the starch makers stood short of them; its mulch half the saps; the
  -- animal loop died at hour 5. The cell takes its own output out of what it reads, so it still sees the contents.
  -- params.relief_keep.)
  -- (Not past relief_keep_s seconds standing full (default 60): logistic's mukmoux renderer stood full of mukmoux
  -- fat its users asked for but could not take as fast; kept, it took no more caged mukmoux, the factory's five
  -- cages stood in front of it as caged mukmoux, and the animal sample's bones stopped at hour 3.)
  local stuck = mem.full_since and tick - mem.full_since > (p.relief_keep_s or 60) * 60
  if p.relief_keep == true and not stuck then
    for _, q in pairs(p.prods) do
      if q.k:sub(1, 5) == "item/" and not q.listen then
        local asked = false
        for _, o in pairs(q.outs) do if o.ch and field(bus(o.ch), 0) > 0 then asked = true end end
        for _, c in pairs(q.hands or {}) do if field(bus(c), 0) > 0 then asked = true end end
        if asked then red[q.k] = (red[q.k] or 0) - 100000 end
      end
    end
    -- (A catalyst it gets back too (an ingredient marked given), when set: its exit opens only once the machine has
    -- stood full past relief_keep_s. Logistic's mukmoux renderers held 1 speaker in and 2 out on ordinary passes,
    -- the exit's count (input and output as one) reached its limit of 3, and the exits took 130-138 of the 1-3
    -- speakers going round in 12 h; the web stopped at hour 10 (the model, seed 2). params.relief_keep_catalyst.)
    if p.relief_keep_catalyst == true then
      for _, g in pairs(p.ings) do
        if g.given and g.k:sub(1, 5) == "item/" then red[g.k] = (red[g.k] or 0) - 100000 end
      end
    end
  end
  for s in pairs(hold) do red[s] = 1 end
  mem.held = 0
  for _ in pairs(hold) do mem.held = mem.held + 1 end
  return red, green
end
