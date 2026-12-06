local out = {}
for name, r in pairs(prototypes.recipe) do
  for _, p in pairs(r.products) do
    local ip = p.independent_probability
    local sp = p.shared_probability
    if (ip and ip < 1) or (sp and (sp.min > 0 or sp.max < 1)) or (p.probability and p.probability < 1) then
      out[#out+1] = name .. "\t" .. p.name .. "\t" .. tostring(ip) .. "\t" .. (sp and (sp.min .. "-" .. sp.max) or "-") .. "\t" .. tostring(p.probability)
    end
  end
end
helpers.write_file("probs.tsv", table.concat(out, "\n"), false, 0)
rcon.print(#out)
