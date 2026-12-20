class Base
  def save; end
end

module Pre
  def save; end
end

module Quiet
  def other; end
end

class A < Base
  prepend Pre
  alias_method :a1, :save
end

class B < Base
  prepend Pre

  def save; end
  alias_method :b1, :save
end

class C < Base
  prepend Quiet

  def save; end
  alias c1 save
end
