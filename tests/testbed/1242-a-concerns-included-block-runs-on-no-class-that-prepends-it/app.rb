class Root
  def self.q; end
  def self.r; end
end

module A
  def q; end
end

module B
  extend ActiveSupport::Concern

  included do
    extend A
    q
  end
end

module D
  include B
end

class X < Root
  prepend B, A
end

module E
  extend ActiveSupport::Concern

  prepended do
    r
  end
end

class Z < Root
  prepend E
end
