module Reg
  extend self
  KindA = 1
  def pick(n) = const_get("Kind#{n}")
end

module Fn
  module_function
  TypeA = 1
  def pick(n); const_get("Type#{n}"); end
end

module Palette
  ShadeRed = 1
  ALL = %w[Red].map { |n| const_get("Shade#{n}") }
end

module Unheld
  ToneA = 1
  def pick(n); const_get("Tone#{n}"); end
end
