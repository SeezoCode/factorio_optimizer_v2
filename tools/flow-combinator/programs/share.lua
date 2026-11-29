-- share: beside the inserters putting one product onto one belt. Their hand pulses on its green wire are counted
-- (params.item, counted as "green:" .. item); the total goes out on red (params.count_out) to the machine's own
-- network, where the flow program reads it; the hold signals the flow program sets there (params.holds) go back
-- out on green to the inserters.
return function(ctx)
  local p, r, g = ctx.p, {}, {}
  for _, h in pairs(p.holds) do if (ctx.red[h] or 0) > 0 then g[h] = 1 end end
  r[p.count_out] = ctx.count["green:" .. p.item] or 0
  return r, g
end
