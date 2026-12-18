module Lookup
  def find(n) = const_get("Part#{n}")
end

class Catalog
  extend Lookup
  PartA = :catalog_a
end

class Other
  KindB = :other_b
  PartB = :other_b
end
