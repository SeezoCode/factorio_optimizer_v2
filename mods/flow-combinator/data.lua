-- The flow combinator: an arithmetic combinator's body (input and output connectors, red and green each) whose
-- output comes from two hidden constant combinators under it, one wired to the output's red connector and one to its
-- green, set by the program. The arithmetic combinator itself is left without parameters and outputs nothing.
local util = require("util")

local function blank4() return { north = util.empty_sprite(), east = util.empty_sprite(), south = util.empty_sprite(), west = util.empty_sprite() } end

local fc = table.deepcopy(data.raw["arithmetic-combinator"]["arithmetic-combinator"])
fc.name = "flow-combinator"
fc.minable = { mining_time = 0.1, result = "flow-combinator" }
fc.fast_replaceable_group = nil
fc.next_upgrade = nil

local out = table.deepcopy(data.raw["constant-combinator"]["constant-combinator"])
out.name = "flow-combinator-output"
out.flags = { "placeable-off-grid", "not-on-map", "not-blueprintable", "not-deconstructable", "not-repairable",
  "not-flammable", "no-copy-paste", "not-in-kill-statistics", "not-selectable-in-game", "not-upgradable" }
out.hidden = true
out.hidden_in_factoriopedia = true
out.selectable_in_game = false
out.minable = nil
out.fast_replaceable_group = nil
out.next_upgrade = nil
out.corpse = nil
out.dying_explosion = nil
out.collision_mask = { layers = {} }
out.selection_box = nil
out.draw_circuit_wires = false
out.sprites = blank4()
out.activity_led_sprites = blank4()
out.activity_led_light = nil
out.created_effect = nil
out.circuit_wire_max_distance = 3

local item = table.deepcopy(data.raw["item"]["arithmetic-combinator"])
item.name = "flow-combinator"
item.place_result = "flow-combinator"
item.order = (item.order or "c") .. "-f"

data:extend({ fc, out, item, {
  type = "recipe", name = "flow-combinator", enabled = true,
  ingredients = { { type = "item", name = "arithmetic-combinator", amount = 1 }, { type = "item", name = "electronic-circuit", amount = 5 } },
  results = { { type = "item", name = "flow-combinator", amount = 1 } },
} })
