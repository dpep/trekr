class Root
  def self.k; end
end

module N1
  def k; end
end

module N2
  include N1

  def k
    super
  end
end

module N3
  include N2

  def k
    super
  end
end

module A
  extend ActiveSupport::Concern

  included do
    singleton_class.prepend N1
  end
end

class X < Root
  extend N3
  include A
end

class X2 < Root
  extend N3

  class << self
    prepend N1
  end
end
