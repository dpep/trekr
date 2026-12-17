class Gizmo
  def self.for_handler(n) = "Handlers::#{n}".constantize
  def self.kind(n) = const_get("Kind#{n}")

  KindA = Class.new
  Unused = Class.new
end

module Handlers
  class Alpha; end
end

module Orphans
  class Lost; end
end
