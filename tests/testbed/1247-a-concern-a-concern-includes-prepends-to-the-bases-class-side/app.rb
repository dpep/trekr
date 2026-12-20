class Root
  def self.k; end
end

module N1
  def k; end
end

module N2
  def k; end
end

module A
  extend ActiveSupport::Concern

  included do
    singleton_class.prepend N1
  end
end

module B
  extend ActiveSupport::Concern
  include A
end

module D
  extend ActiveSupport::Concern
  include A
end

class X < Root
  include B
end

class Y < X
  extend N2
  include D
end

X.k
Y.k
