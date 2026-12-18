module Admin
  extend ::ActiveSupport::Concern
  include ::Api

  mixes_in_class_methods ::Admin::ClassMethods
end
