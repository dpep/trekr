module Quiet
  def render(*)
    super
  end
end

class Base
  def self.render(*); end
end

class Renderer < Base
  singleton_class.prepend Quiet
end
