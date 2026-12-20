class Root
  def self.k; end
end

module Tracing
  def k; end
end

module Shouting
  def k
    super
  end
end

module Traced
  extend ActiveSupport::Concern

  included do
    singleton_class.include Tracing
  end
end

module Loud
  extend ActiveSupport::Concern

  included do
    singleton_class.prepend Shouting
  end
end

module Cached
  extend ActiveSupport::Concern

  class_methods do
    def k
      super
    end
  end
end

class X < Root
  include Traced
end

class Y < X
  include Cached
end

class P < Root
  include Loud
end

Y.k
P.k
