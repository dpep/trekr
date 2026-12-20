module N1
  def k = "N1"
end
module N3
  def k = "N3"
end
module A
  extend ActiveSupport::Concern
  included do
    singleton_class.prepend N1
  end
end
class X
  include A
end
class Y < X
  extend N3
  include A
end
class X2
  singleton_class.prepend N1
end
class Y2 < X2
  extend N3
  singleton_class.prepend N1
end
class X3
  class << self; prepend N1; end
end
class Y3 < X3
  extend N3
  class << self; prepend N1; end
end
Y.k
Y2.k
Y3.k
