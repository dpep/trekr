module Scoping
  extend ::ActiveSupport::Concern
  include ::Scoping::Default

  mixes_in_class_methods ::Scoping::ClassMethods
end

module Scoping::ClassMethods
  def attrs?; end
end

module Scoping::Default
  extend ::ActiveSupport::Concern

  mixes_in_class_methods ::Scoping::Default::ClassMethods
end

module Scoping::Default::ClassMethods
  def attrs?; end
end

class Base
  include ::Scoping
  include ::Scoping::Default
  extend ::Scoping::ClassMethods
  extend ::Scoping::Default::ClassMethods
end
